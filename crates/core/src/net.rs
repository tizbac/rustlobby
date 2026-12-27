// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

use lobby_protocol::{ClientCommand, ServerMessage};
use serde::{Deserialize, Serialize};

/// Events produced by the network thread and consumed by the lobby core/UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum NetEvent {
    Connected,
    Outgoing(ClientCommand),
    IncomingRaw(String),
    Message(ServerMessage),
    Disconnected(String),
    Error(String),
}
#[cfg(not(target_arch = "wasm32"))]
mod desktop {
    use std::io::{self, Read, Write};
    use std::net::{Shutdown, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use crossbeam_channel::{unbounded, Receiver, Sender};
    use lobby_protocol::{encode_line, ClientCommand, LobbyProtocol, ServerMessage};
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme};

    use super::NetEvent;


/// Insecure certificate verifier matching SkyLobby's behaviour: the Spring
/// lobby protocol traditionally uses self-signed certificates and does not
/// provide a CA chain. StartTLS here protects the password/session in transit
/// rather than authenticating the server against a CA.
#[derive(Debug)]
struct AcceptAnyServerCert;

impl ServerCertVerifier for AcceptAnyServerCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![
            SignatureScheme::RSA_PKCS1_SHA1,
            SignatureScheme::ECDSA_SHA1_Legacy,
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512,
            SignatureScheme::ECDSA_NISTP521_SHA512,
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::RSA_PSS_SHA384,
            SignatureScheme::RSA_PSS_SHA512,
            SignatureScheme::ED25519,
            SignatureScheme::ED448,
        ]
    }
}

/// Threaded TCP client for a lobby protocol, with Spring STLS StartTLS
/// support. The protocol codec is injected so it can be swapped independently.
pub struct LobbyClient {
    protocol: Arc<dyn LobbyProtocol>,
    events_tx: Sender<NetEvent>,
    events_rx: Receiver<NetEvent>,
    cmd_tx: Option<Sender<ClientCommand>>,
    thread: Option<thread::JoinHandle<()>>,
    connected: Arc<AtomicBool>,
    /// Optional callback used to wake an idle event loop when network
    /// traffic arrives (egui's `Context::request_repaint`).
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    /// StartTLS command to negotiate before login; `None` disables TLS.
    starttls: Option<String>,
}

/// Channel sender that notifies the UI event loop after enqueuing an event.
#[derive(Clone)]
struct EventSink {
    tx: Sender<NetEvent>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl EventSink {
    fn send(&self, ev: NetEvent) -> Result<(), crossbeam_channel::SendError<NetEvent>> {
        let result = self.tx.send(ev);
        if result.is_ok() {
            if let Some(wake) = &self.wake {
                wake();
            }
        }
        result
    }
}

impl LobbyClient {
    pub fn new(protocol: Arc<dyn LobbyProtocol>) -> Self {
        Self::new_with_optional_wake(protocol, None)
    }

    /// Construct a client whose background thread wakes the given callback
    /// whenever it enqueues a network event.
    pub fn new_with_wake(
        protocol: Arc<dyn LobbyProtocol>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self::new_with_optional_wake(protocol, Some(wake))
    }

    fn new_with_optional_wake(
        protocol: Arc<dyn LobbyProtocol>,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        let (events_tx, events_rx) = unbounded();
        Self {
            protocol,
            events_tx,
            events_rx,
            cmd_tx: None,
            thread: None,
            connected: Arc::new(AtomicBool::new(false)),
            wake,
            starttls: Some("STLS".into()),
        }
    }

    pub fn protocol(&self) -> Arc<dyn LobbyProtocol> {
        self.protocol.clone()
    }

    pub fn set_starttls(&mut self, command: Option<String>) {
        self.starttls = command;
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    pub fn is_active(&self) -> bool {
        self.cmd_tx.is_some()
    }

    /// Start connecting on a background thread. `initial` commands are sent
    /// after the connection is ready (after STLS when enabled).
    pub fn connect(
        &mut self,
        host: String,
        port: u16,
        initial: Vec<ClientCommand>,
    ) -> Result<(), String> {
        // If a previous attempt/session is still running, stop it and wait
        // briefly so a failed login can be retried cleanly.
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(ClientCommand::Exit {
                reason: Some("Reconnecting".into()),
            });
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        self.connected.store(false, Ordering::Relaxed);
        while self.events_rx.try_recv().is_ok() {}
        let (cmd_tx, cmd_rx) = unbounded::<ClientCommand>();
        self.cmd_tx = Some(cmd_tx);
        let events = EventSink {
            tx: self.events_tx.clone(),
            wake: self.wake.clone(),
        };
        let protocol = self.protocol.clone();
        let connected = self.connected.clone();
        let starttls = self.starttls.clone();

        match thread::Builder::new()
            .name("lobby-network".into())
            .spawn(move || {
                network_thread(
                    host,
                    port,
                    initial,
                    protocol,
                    events,
                    cmd_rx,
                    connected,
                    starttls,
                );
            }) {
            Ok(handle) => {
                self.thread = Some(handle);
                Ok(())
            }
            Err(e) => {
                self.cmd_tx = None;
                Err(format!("spawn network thread: {e}"))
            }
        }
    }

    pub fn send(&self, cmd: ClientCommand) -> Result<(), String> {
        let tx = self
            .cmd_tx
            .as_ref()
            .ok_or_else(|| "not connected".to_string())?;
        let _ = self.events_tx.send(NetEvent::Outgoing(cmd.clone()));
        if let Some(wake) = &self.wake {
            wake();
        }
        tx.send(cmd).map_err(|_| "connection closed".to_string())
    }

    pub fn disconnect(&mut self, reason: Option<String>) {
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(ClientCommand::Exit { reason });
        }
    }

    pub fn clear_connection(&mut self) {
        self.cmd_tx = None;
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        self.connected.store(false, Ordering::Relaxed);
    }

    pub fn try_recv(&self) -> Result<NetEvent, crossbeam_channel::TryRecvError> {
        self.events_rx.try_recv()
    }

    pub fn drain(&self) -> Vec<NetEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.events_rx.try_recv() {
            out.push(ev);
        }
        out
    }
}

fn is_would_block(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut
}

fn write_all_nonblocking(stream: &mut TcpStream, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        match stream.write(data) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "failed to write to socket",
                ))
            }
            Ok(n) => data = &data[n..],
            Err(e) if is_would_block(&e) => thread::sleep(Duration::from_millis(2)),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

struct TlsClient {
    conn: ClientConnection,
}

impl TlsClient {
    fn new(host: &str) -> Result<Self, String> {
        let provider = rustls::crypto::ring::default_provider();
        let config = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("TLS config: {e}"))?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCert))
            .with_no_client_auth();
        let server_name = match ServerName::try_from(host.to_string()) {
            Ok(n) => n,
            Err(_) => ServerName::try_from("localhost")
                .map_err(|e| format!("TLS server name: {e}"))?,
        };
        let conn = ClientConnection::new(Arc::new(config), server_name)
            .map_err(|e| format!("TLS connection: {e}"))?;
        Ok(Self { conn })
    }

    fn flush(&mut self, stream: &mut TcpStream) -> io::Result<()> {
        while self.conn.wants_write() {
            match self.conn.write_tls(stream) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) if is_would_block(&e) => {
                    // Socket buffer full: wait briefly and retry.
                    thread::sleep(Duration::from_millis(1));
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn handshake(&mut self, stream: &mut TcpStream) -> Result<(), String> {
        let start = Instant::now();
        loop {
            self.flush(stream)
                .map_err(|e| format!("TLS handshake write: {e}"))?;
            if !self.conn.is_handshaking() {
                let _ = self.flush(stream);
                return Ok(());
            }
            if start.elapsed() > Duration::from_secs(15) {
                return Err("TLS handshake timed out".into());
            }
            match self.conn.read_tls(stream) {
                Ok(0) => return Err("server closed connection during TLS handshake".into()),
                Ok(_) => {
                    self.conn
                        .process_new_packets()
                        .map_err(|e| format!("TLS handshake: {e}"))?;
                }
                Err(e) if is_would_block(&e) => {
                    thread::sleep(Duration::from_millis(3));
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("TLS handshake read: {e}")),
            }
        }
    }

    fn write_line(&mut self, stream: &mut TcpStream, line: &str) -> io::Result<()> {
        self.conn
            .writer()
            .write_all(line.as_bytes())
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        self.flush(stream)
    }

    /// Returns true if data was read, false on WouldBlock.
    fn read_available(
        &mut self,
        stream: &mut TcpStream,
        pending: &mut Vec<u8>,
    ) -> Result<bool, String> {
        let mut any = false;
        loop {
            match self.conn.read_tls(stream) {
                Ok(0) => {
                    // Clean close_notify or EOF.
                    return Err("server closed the TLS connection".into());
                }
                Ok(_) => {
                    any = true;
                    self.conn
                        .process_new_packets()
                        .map_err(|e| format!("TLS error: {e}"))?;
                    let mut buf = [0u8; 8192];
                    loop {
                        match self.conn.reader().read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => pending.extend_from_slice(&buf[..n]),
                            Err(e) if is_would_block(&e) => break,
                            Err(e) => return Err(format!("TLS read: {e}")),
                        }
                    }
                    self.flush(stream)
                        .map_err(|e| format!("TLS flush: {e}"))?;
                }
                Err(e) if is_would_block(&e) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("TLS socket read: {e}")),
            }
        }
        Ok(any)
    }
}

fn take_lines(pending: &mut Vec<u8>) -> Vec<String> {
    let mut lines = Vec::new();
    while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
        let mut line_bytes: Vec<u8> = pending.drain(..=pos).collect();
        if line_bytes.last() == Some(&b'\n') {
            line_bytes.pop();
        }
        if line_bytes.last() == Some(&b'\r') {
            line_bytes.pop();
        }
        let line = String::from_utf8_lossy(&line_bytes).into_owned();
        lines.push(line);
    }
    lines
}

#[allow(clippy::too_many_arguments)]
fn network_thread(
    host: String,
    port: u16,
    initial: Vec<ClientCommand>,
    protocol: Arc<dyn LobbyProtocol>,
    events: EventSink,
    cmd_rx: Receiver<ClientCommand>,
    connected: Arc<AtomicBool>,
    starttls: Option<String>,
) {
    let addr = format!("{host}:{port}");
    let mut stream = match TcpStream::connect(&addr) {
        Ok(s) => s,
        Err(e) => {
            connected.store(false, Ordering::Relaxed);
            let _ = events.send(NetEvent::Disconnected(format!(
                "connect to {addr} failed: {e}"
            )));
            return;
        }
    };
    let _ = stream.set_nodelay(true);
    if let Err(e) = stream.set_nonblocking(true) {
        connected.store(false, Ordering::Relaxed);
        let _ = events.send(NetEvent::Disconnected(format!("socket setup failed: {e}")));
        return;
    }
    connected.store(true, Ordering::Relaxed);
    let _ = events.send(NetEvent::Connected);

    let mut pending: Vec<u8> = Vec::new();
    let mut tls: Option<TlsClient> = None;
    let mut ready_to_send = starttls.is_none();
    let mut initial_to_send = Some(initial);
    let mut queued_outgoing: Vec<ClientCommand> = Vec::new();
    let mut stls_sent = false;
    let mut stls_awaiting = false;
    let mut seen_first_line = false;
    let mut shutdown_requested: Option<String> = None;

    'outer: loop {
        // Collect outgoing commands.
        loop {
            match cmd_rx.try_recv() {
                Ok(cmd) => {
                    let exit_reason = match &cmd {
                        ClientCommand::Exit { reason } => {
                            Some(reason.clone().unwrap_or_else(|| "logout".into()))
                        }
                        _ => None,
                    };
                    queued_outgoing.push(cmd);
                    if let Some(reason) = exit_reason {
                        shutdown_requested = Some(reason);
                        break;
                    }
                }
                Err(crossbeam_channel::TryRecvError::Empty) => break,
                Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    shutdown_requested = Some("client dropped".into());
                    break;
                }
            }
        }

        // Flush outgoing when ready.
        if ready_to_send {
            // Send initial commands once.
            if let Some(initial) = initial_to_send.take() {
                for cmd in initial {
                    let _ = events.send(NetEvent::Outgoing(cmd.clone()));
                    match encode_line(protocol.as_ref(), &cmd) {
                        Ok(line) => {
                            let res = if let Some(t) = tls.as_mut() {
                                t.write_line(&mut stream, &line)
                            } else {
                                write_all_nonblocking(&mut stream, line.as_bytes())
                            };
                            if let Err(e) = res {
                                let _ = events.send(NetEvent::Disconnected(format!(
                                    "write failed: {e}"
                                )));
                                connected.store(false, Ordering::Relaxed);
                                break 'outer;
                            }
                        }
                        Err(e) => {
                            let _ = events.send(NetEvent::Error(format!("encode error: {e}")));
                        }
                    }
                }
            }
            let queued = std::mem::take(&mut queued_outgoing);
            for cmd in queued {
                if matches!(cmd, ClientCommand::Exit { .. }) {
                    // We'll handle shutdown after flushing.
                }
                match encode_line(protocol.as_ref(), &cmd) {
                    Ok(line) => {
                        let res = if let Some(t) = tls.as_mut() {
                            t.write_line(&mut stream, &line)
                        } else {
                            write_all_nonblocking(&mut stream, line.as_bytes())
                        };
                        if let Err(e) = res {
                            let _ = events.send(NetEvent::Disconnected(format!(
                                "write failed: {e}"
                            )));
                            connected.store(false, Ordering::Relaxed);
                            break 'outer;
                        }
                    }
                    Err(e) => {
                        let _ = events.send(NetEvent::Error(format!("encode error: {e}")));
                    }
                }
            }
        }

        if let Some(reason) = shutdown_requested.take() {
            if let Some(t) = tls.as_mut() {
                t.conn.send_close_notify();
                let _ = t.flush(&mut stream);
            }
            let _ = stream.shutdown(Shutdown::Both);
            connected.store(false, Ordering::Relaxed);
            let _ = events.send(NetEvent::Disconnected(reason));
            break;
        }

        // Read available data.
        let mut received_any = false;
        match tls.as_mut() {
            Some(t) => match t.read_available(&mut stream, &mut pending) {
                Ok(any) => received_any = any,
                Err(e) => {
                    connected.store(false, Ordering::Relaxed);
                    let _ = events.send(NetEvent::Disconnected(e));
                    break;
                }
            },
            None => {
                let mut buf = [0u8; 8192];
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) => {
                            connected.store(false, Ordering::Relaxed);
                            let _ = events.send(NetEvent::Disconnected(
                                "server closed the connection".into(),
                            ));
                            break 'outer;
                        }
                        Ok(n) => {
                            pending.extend_from_slice(&buf[..n]);
                            received_any = true;
                        }
                        Err(e) if is_would_block(&e) => break,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => {
                            connected.store(false, Ordering::Relaxed);
                            let _ = events.send(NetEvent::Disconnected(format!(
                                "read failed: {e}"
                            )));
                            break 'outer;
                        }
                    }
                }
            }
        }

        // Process complete lines.
        let lines = take_lines(&mut pending);
        for clean in lines {
            if clean.is_empty() {
                continue;
            }
            let _ = events.send(NetEvent::IncomingRaw(clean.clone()));
            let decoded = match protocol.decode(&clean) {
                Ok(m) => m,
                Err(e) => {
                    let _ = events.send(NetEvent::Error(format!(
                        "decode error: {e} (line: {clean})"
                    )));
                    continue;
                }
            };
            let _ = events.send(NetEvent::Message(decoded.clone()));

            // StartTLS negotiation state machine.
            if !seen_first_line {
                seen_first_line = true;
                if let Some(cmd) = starttls.as_ref() {
                    if !stls_sent {
                        let line = format!("{cmd}\n");
                        if let Err(e) = write_all_nonblocking(&mut stream, line.as_bytes()) {
                            connected.store(false, Ordering::Relaxed);
                            let _ = events.send(NetEvent::Disconnected(format!(
                                "could not send StartTLS: {e}"
                            )));
                            break 'outer;
                        }
                        let _ = events.send(NetEvent::Outgoing(ClientCommand::Raw(
                            cmd.clone(),
                        )));
                        stls_sent = true;
                        stls_awaiting = true;
                    }
                }
            } else if stls_awaiting {
                let is_ok = matches!(&decoded, ServerMessage::Ok { cmd, .. } if cmd.trim().eq_ignore_ascii_case("STLS"));
                if is_ok {
                    stls_awaiting = false;
                    match TlsClient::new(&host) {
                        Ok(mut client) => {
                            if let Err(e) = client.handshake(&mut stream) {
                                connected.store(false, Ordering::Relaxed);
                                let _ = events.send(NetEvent::Disconnected(format!(
                                    "TLS failed: {e}"
                                )));
                                break 'outer;
                            }
                            tls = Some(client);
                            ready_to_send = true;
                        }
                        Err(e) => {
                            connected.store(false, Ordering::Relaxed);
                            let _ = events.send(NetEvent::Disconnected(format!(
                                "TLS setup failed: {e}"
                            )));
                            break 'outer;
                        }
                    }
                    // Any bytes after OK are not expected to be TLS data yet.
                    pending.clear();
                    break;
                } else if matches!(&decoded, ServerMessage::Failed { .. })
                    || matches!(&decoded, ServerMessage::Unknown { .. })
                {
                    // Server does not support STLS: continue in plaintext.
                    stls_awaiting = false;
                    ready_to_send = true;
                }
            }
        }

        if !received_any {
            thread::sleep(Duration::from_millis(5));
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

}

#[cfg(not(target_arch = "wasm32"))]
pub use desktop::LobbyClient;

#[cfg(target_arch = "wasm32")]
mod wasm {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use crossbeam_channel::{
        unbounded, Receiver, Sender, TryRecvError,
    };
    use lobby_protocol::{ClientCommand, LobbyProtocol};

    use super::NetEvent;

    thread_local! {
        static INBOX: RefCell<VecDeque<NetEvent>> = const { RefCell::new(VecDeque::new()) };
        /// Whether the native messaging host is available. Set from
        /// `bridge_native_status` messages sent by the extension background
        /// script; when false the page must degrade (no unitsync/downloads/
        /// game launch, and lobby needs a relay).
        static NATIVE: Cell<bool> = const { Cell::new(true) };
    }

    pub struct LobbyClient {
        protocol: Arc<dyn LobbyProtocol>,
        events_tx: Sender<NetEvent>,
        events_rx: Receiver<NetEvent>,
        connected: Arc<AtomicBool>,
        active: Arc<AtomicBool>,
        starttls: Option<String>,
    }

    fn poll_bridge_events(connected: &Arc<AtomicBool>, active: &Arc<AtomicBool>) {
        for msg in lobby_web_bridge::poll_matching(&[
            "lobby_event",
            "bridge_native_status",
        ]) {
            let kind = msg.get("kind").and_then(|v| v.as_str()).unwrap_or("");
            if kind == "bridge_native_status" {
                let native = msg
                    .get("native")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                NATIVE.with(|n| n.set(native));
                continue;
            }
            if kind != "lobby_event" {
                continue;
            }
            if let Some(ev_val) = msg.get("event") {
                if let Ok(ev) = serde_json::from_value::<NetEvent>(ev_val.clone()) {
                    match &ev {
                        NetEvent::Connected => connected.store(true, Ordering::Relaxed),
                        NetEvent::Disconnected(_) => {
                            connected.store(false, Ordering::Relaxed);
                            active.store(false, Ordering::Relaxed);
                        }
                        _ => {}
                    }
                    INBOX.with(|q| q.borrow_mut().push_back(ev));
                }
            }
        }
    }

    impl LobbyClient {
        pub fn new(protocol: Arc<dyn LobbyProtocol>) -> Self {
            lobby_web_bridge::init();
            let (events_tx, events_rx) = unbounded();
            Self {
                protocol,
                events_tx,
                events_rx,
                connected: Arc::new(AtomicBool::new(false)),
                active: Arc::new(AtomicBool::new(false)),
                starttls: Some("STLS".into()),
            }
        }
        pub fn new_with_wake(
            protocol: Arc<dyn LobbyProtocol>,
            _wake: Arc<dyn Fn() + Send + Sync>,
        ) -> Self {
            Self::new(protocol)
        }
        pub fn protocol(&self) -> Arc<dyn LobbyProtocol> {
            self.protocol.clone()
        }
        pub fn set_starttls(&mut self, command: Option<String>) {
            self.starttls = command;
        }
        pub fn is_connected(&self) -> bool {
            poll_bridge_events(&self.connected, &self.active);
            self.connected.load(Ordering::Relaxed)
        }
        /// True when the native messaging host bridge is available.
        pub fn native_available(&self) -> bool {
            poll_bridge_events(&self.connected, &self.active);
            NATIVE.with(|n| n.get())
        }
        pub fn is_active(&self) -> bool {
            poll_bridge_events(&self.connected, &self.active);
            self.active.load(Ordering::Relaxed)
        }
        pub fn connect(
            &mut self,
            host: String,
            port: u16,
            initial: Vec<ClientCommand>,
        ) -> Result<(), String> {
            if self.active.load(Ordering::Relaxed) {
                lobby_web_bridge::send(serde_json::json!({
                    "kind": "lobby_disconnect",
                    "reason": "Reconnecting",
                }));
            }
            if !self.native_available() {
                self.active.store(false, Ordering::Relaxed);
                return Err(
                    "Native host not installed: install it (or configure a lobby relay) to connect to a lobby server".into(),
                );
            }
            self.active.store(true, Ordering::Relaxed);
            self.connected.store(false, Ordering::Relaxed);
            let initial: Vec<serde_json::Value> = initial
                .iter()
                .filter_map(|c| serde_json::to_value(c).ok())
                .collect();
            lobby_web_bridge::send(serde_json::json!({
                "kind": "lobby_connect",
                "host": host,
                "port": port,
                "initial": initial,
                "starttls": self.starttls,
            }));
            Ok(())
        }
        pub fn clear_connection(&mut self) {
            self.connected.store(false, Ordering::Relaxed);
            self.active.store(false, Ordering::Relaxed);
        }
        pub fn disconnect(&mut self, reason: Option<String>) {
            lobby_web_bridge::send(serde_json::json!({
                "kind": "lobby_disconnect",
                "reason": reason,
            }));
            self.connected.store(false, Ordering::Relaxed);
            self.active.store(false, Ordering::Relaxed);
        }
        pub fn send(&mut self, cmd: ClientCommand) -> Result<(), String> {
            poll_bridge_events(&self.connected, &self.active);
            if !self.active.load(Ordering::Relaxed) {
                return Err("not connected to a server".into());
            }
            let command = serde_json::to_value(&cmd).map_err(|e| e.to_string())?;
            lobby_web_bridge::send(serde_json::json!({
                "kind": "lobby_send",
                "command": command,
            }));
            Ok(())
        }
        pub fn try_recv(&self) -> Result<NetEvent, TryRecvError> {
            poll_bridge_events(&self.connected, &self.active);
            INBOX.with(|q| q.borrow_mut().pop_front().ok_or(TryRecvError::Empty))
        }
        pub fn drain(&self) -> Vec<NetEvent> {
            poll_bridge_events(&self.connected, &self.active);
            INBOX.with(|q| q.borrow_mut().drain(..).collect())
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use wasm::LobbyClient;
