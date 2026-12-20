// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Small bell notification sound generated in code and played through the
//! system audio tool (paplay / pw-play / aplay / ffplay / mpv).

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn bell_wav_bytes() -> Vec<u8> {
    const SAMPLE_RATE: u32 = 44_100;
    const DURATION_SECS: f32 = 0.9;
    let samples = (SAMPLE_RATE as f32 * DURATION_SECS) as usize;
    let mut data = Vec::with_capacity(samples * 2);
    for i in 0..samples {
        let t = i as f32 / SAMPLE_RATE as f32;
        let attack = (t / 0.008).min(1.0);
        // Bell partials with exponential decays, slightly detuned for a richer ring.
        let mut v = 0.0f32;
        for (freq, amp, decay) in [
            (880.0f32, 0.45f32, 2.8f32),
            (1760.0, 0.28, 3.6),
            (2637.0, 0.16, 5.0),
            (3520.0, 0.08, 7.5),
            (660.0, 0.12, 2.2),
        ] {
            v += amp * (std::f32::consts::TAU * freq * t).sin() * (-decay * t).exp();
        }
        // Second softer strike for a classic "ding-ding" ring.
        if t > 0.16 {
            let t2 = t - 0.16;
            let a2 = (t2 / 0.008).min(1.0);
            v += 0.35 * a2 * (std::f32::consts::TAU * 880.0 * t2).sin() * (-3.2 * t2).exp();
        }
        let sample = (v * attack * 0.55).clamp(-1.0, 1.0);
        data.extend_from_slice(&((sample * i16::MAX as f32) as i16).to_le_bytes());
    }
    let data_len = data.len() as u32;
    let mut wav = Vec::with_capacity(44 + data.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(&data);
    wav
}

fn bell_wav_path() -> PathBuf {
    std::env::temp_dir().join(format!("rustlobby-bell-{}.wav", std::process::id()))
}

fn write_bell_file() -> Option<PathBuf> {
    let path = bell_wav_path();
    if !path.is_file() {
        fs::write(&path, bell_wav_bytes()).ok()?;
    }
    Some(path)
}

fn spawn_player(program: &str, args: &[String]) -> bool {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

/// Play the notification bell asynchronously. Silently does nothing if no
/// supported audio player is available.
#[cfg(target_arch = "wasm32")]
pub fn play_bell() {
    lobby_web_bridge::send(serde_json::json!({"kind": "play_bell"}));
}

#[cfg(not(target_arch = "wasm32"))]
pub fn play_bell() {
    std::thread::spawn(|| {
        let Some(path) = write_bell_file() else {
            return;
        };
        let path_str = path.to_string_lossy().into_owned();
        let attempts: Vec<(&str, Vec<String>)> = vec![
            ("paplay", vec![path_str.clone()]),
            ("pw-play", vec![path_str.clone()]),
            ("aplay", vec!["-q".into(), path_str.clone()]),
            (
                "ffplay",
                vec![
                    "-nodisp".into(),
                    "-autoexit".into(),
                    "-loglevel".into(),
                    "quiet".into(),
                    path_str.clone(),
                ],
            ),
            (
                "mpv",
                vec![
                    "--no-video".into(),
                    "--really-quiet".into(),
                    path_str.clone(),
                ],
            ),
            ("canberra-gtk-play", vec!["-f".into(), path_str.clone()]),
        ];
        for (program, args) in attempts {
            if spawn_player(program, &args) {
                break;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bell_wav_has_valid_header() {
        let wav = bell_wav_bytes();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[36..40], b"data");
        let data_len = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
        assert_eq!(wav.len(), 44 + data_len);
        assert!(data_len > 44_100);
    }
}
