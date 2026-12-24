// Shared background service-worker/background script.
const api = globalThis.browser || globalThis.chrome;
const HOST_NAME = "com.rustlobby.bridge";
const ports = new Map();

function getPort(tabId) {
  let port = ports.get(tabId);
  if (port) return port;
  try {
    port = api.runtime.connectNative(HOST_NAME);
  } catch (e) {
    return null;
  }
  ports.set(tabId, port);
  port.onMessage.addListener((msg) => {
    try { api.tabs.sendMessage(tabId, { source: "rustlobby-bg", payload: msg }); } catch (_) {}
  });
  port.onDisconnect.addListener(() => {
    ports.delete(tabId);
    try {
      api.tabs.sendMessage(tabId, {
        source: "rustlobby-bg",
        payload: {
          kind: "lobby_event",
          event: { Error: "Native host disconnected: " + (api.runtime.lastError?.message || "not installed") }
        }
      });
    } catch (_) {}
  });
  return port;
}

function sendToTab(tabId, payload) {
  try {
    api.tabs.sendMessage(tabId, { source: "rustlobby-bg", payload });
  } catch (_) {}
}

api.runtime.onMessage.addListener((msg, sender) => {
  if (!msg || msg.source !== "rustlobby-page" || !sender.tab) return;
  const tabId = sender.tab.id;
  const port = getPort(tabId);
  if (msg.payload && msg.payload.kind === "bridge_probe") {
    sendToTab(tabId, { kind: "bridge_native_status", native: port !== null });
    return;
  }
  if (!port) {
    // Native host missing: tell the page so it can degrade gracefully
    // (lobby via relay when configured; unitsync/downloads/launch disabled).
    sendToTab(tabId, { kind: "bridge_native_status", native: false });
    return;
  }
  try { port.postMessage(msg.payload); } catch (_) {}
});
