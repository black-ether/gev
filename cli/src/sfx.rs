//! CLI sound effects (prototype): typing ambience while shell
//! commands execute, a synthesized "tada" fanfare on the final
//! answer, and a synthesized error tone.
//!
//! No audio dependency: playback is platform-native (Windows
//! `PlaySoundW` via direct FFI, `afplay` on macOS, `paplay`/`aplay`
//! on Linux) and every failure is silent. SFX never blocks or
//! fails a turn, except the deliberate end-of-turn wait in
//! one-shot mode so the tada is not cut off by process exit.
//!
//! Playback is single-channel (a `PlaySoundW` property): sounds
//! never overlap; starting one replaces whatever is playing.

use gev_ai::session::Outcome;
use std::io::IsTerminal as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Jojo's typing clips: 16 kHz mono 16-bit WAV. One is picked at
/// random each time typing starts; it loops while commands run and
/// always plays through at least once, even for a fast command.
const TYPING_CLIPS: &[(&[u8], Duration)] = &[
    (
        include_bytes!("../assets/sfx/typing-real-loop.wav"),
        Duration::from_millis(3000),
    ),
    (
        include_bytes!("../assets/sfx/typing-real-editing.wav"),
        Duration::from_millis(2200),
    ),
    (
        include_bytes!("../assets/sfx/typing-real-burst.wav"),
        Duration::from_millis(1700),
    ),
];

const SAMPLE_RATE: u32 = 16_000;
const TADA_LEN: Duration = Duration::from_millis(850);
const ERROR_LEN: Duration = Duration::from_millis(380);

/// One turn's sound state. Construct with the resolved setting;
/// disabled or non-terminal means every method is a no-op.
pub(crate) struct Sfx {
    enabled: bool,
    running: usize,
    typing_since: Option<(Instant, Duration)>,
    generation: Arc<AtomicU64>,
    player: Player,
}

impl Sfx {
    pub(crate) fn new(setting_on: bool) -> Sfx {
        Sfx {
            enabled: setting_on && std::io::stderr().is_terminal(),
            running: 0,
            typing_since: None,
            generation: Arc::new(AtomicU64::new(0)),
            player: Player::default(),
        }
    }

    /// Test constructor: explicit gate, no terminal probe.
    #[cfg(test)]
    fn with_gate(enabled: bool) -> Sfx {
        Sfx {
            enabled,
            running: 0,
            typing_since: None,
            generation: Arc::new(AtomicU64::new(0)),
            player: Player::default(),
        }
    }

    pub(crate) fn observe(&mut self, outcome: &Outcome) {
        if !self.enabled {
            return;
        }
        match outcome {
            Outcome::ExecutionStarted { .. } => {
                self.running += 1;
                if self.typing_since.is_none() {
                    let (clip, len) = pick_clip();
                    self.typing_since = Some((Instant::now(), len));
                    self.generation.fetch_add(1, Ordering::SeqCst);
                    self.player.play_loop(clip);
                }
            }
            Outcome::ExecutionCompleted { .. } | Outcome::ExecutionRefused { .. } => {
                self.running = self.running.saturating_sub(1);
                if self.running == 0 {
                    self.stop_typing_deferred();
                }
            }
            _ => {}
        }
    }

    /// Stop typing, but let the current clip play through once: a
    /// command that finishes in 200 ms still gets a full clip. The
    /// deferred stop is cancelled if typing restarts meanwhile.
    fn stop_typing_deferred(&mut self) {
        let Some((since, len)) = self.typing_since.take() else {
            return;
        };
        let elapsed = since.elapsed();
        if elapsed >= len {
            self.player.stop();
            return;
        }
        let generation = self.generation.load(Ordering::SeqCst);
        let counter = self.generation.clone();
        let player = self.player.clone();
        std::thread::spawn(move || {
            std::thread::sleep(len - elapsed);
            if counter.load(Ordering::SeqCst) == generation {
                player.stop();
            }
        });
    }

    fn typing_remaining(&self) -> Duration {
        match self.typing_since {
            Some((since, len)) => len.saturating_sub(since.elapsed()),
            None => Duration::ZERO,
        }
    }

    /// Turn over. Success: typing plays through its clip, then the
    /// tada. Failure: error tone immediately. Interrupted: silence.
    /// `wait` blocks until the sequence has played — required in
    /// one-shot mode, where process exit would otherwise cut the
    /// tada off; chat loops pass `false` and a thread sequences it.
    pub(crate) fn finish(&mut self, success: bool, interrupted: bool, wait: bool) {
        if !self.enabled {
            return;
        }
        self.running = 0;
        let remaining = self.typing_remaining();
        self.typing_since = None;
        self.generation.fetch_add(1, Ordering::SeqCst);
        if interrupted {
            self.player.stop();
            return;
        }
        if !success {
            self.player.play_once(&error_wav());
            if wait {
                std::thread::sleep(ERROR_LEN);
            }
            return;
        }
        if remaining.is_zero() {
            self.player.play_once(&tada_wav());
            if wait {
                std::thread::sleep(TADA_LEN);
            }
            return;
        }
        // Typing clip still playing: tada follows it.
        let player = self.player.clone();
        let sequence = move || {
            std::thread::sleep(remaining);
            player.play_once(&tada_wav());
            std::thread::sleep(TADA_LEN);
        };
        if wait {
            sequence();
        } else {
            std::thread::spawn(sequence);
        }
    }
}

impl Drop for Sfx {
    fn drop(&mut self) {
        if self.typing_since.is_some() {
            self.player.stop();
        }
    }
}

fn pick_clip() -> (&'static [u8], Duration) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as usize)
        .unwrap_or(0);
    TYPING_CLIPS[nanos % TYPING_CLIPS.len()]
}

// ---- Synthesized tones ---------------------------------------------

fn wav(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Append one enveloped note: sine + soft harmonic, exponential decay.
fn note(samples: &mut Vec<i16>, freq: f32, seconds: f32, amplitude: f32) {
    let count = (SAMPLE_RATE as f32 * seconds) as usize;
    for i in 0..count {
        let t = i as f32 / SAMPLE_RATE as f32;
        let envelope = (-3.0 * t / seconds).exp();
        let phase = std::f32::consts::TAU * freq * t;
        let value = phase.sin() + 0.35 * (2.0 * phase).sin() + 0.12 * (3.0 * phase).sin();
        let scaled = value / 1.47 * amplitude * envelope;
        samples.push((scaled * i16::MAX as f32) as i16);
    }
}

/// "Tada": C5–E5–G5 arpeggio into a held C6, ~0.85 s.
fn tada_wav() -> Vec<u8> {
    let mut samples = Vec::new();
    note(&mut samples, 523.25, 0.11, 0.55);
    note(&mut samples, 659.25, 0.11, 0.55);
    note(&mut samples, 783.99, 0.11, 0.55);
    note(&mut samples, 1046.50, 0.52, 0.65);
    wav(&samples)
}

/// Error: descending A3→E3, ~0.38 s.
fn error_wav() -> Vec<u8> {
    let mut samples = Vec::new();
    note(&mut samples, 220.00, 0.16, 0.5);
    note(&mut samples, 164.81, 0.22, 0.5);
    wav(&samples)
}

// ---- Playback --------------------------------------------------------

#[derive(Clone, Default)]
struct Player {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    child: Arc<Mutex<Option<std::process::Child>>>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    generation: Arc<AtomicU64>,
}

impl Player {
    fn play_once(&self, wav_bytes: &[u8]) {
        self.stop();
        play(wav_bytes, false, self);
    }

    fn play_loop(&self, wav_bytes: &[u8]) {
        self.stop();
        play(wav_bytes, true, self);
    }

    fn stop(&self) {
        stop(self);
    }
}

#[cfg(windows)]
fn play(wav_bytes: &[u8], looping: bool, _player: &Player) {
    // PlaySoundW is single-channel and asynchronous with SND_MEMORY;
    // the buffer must stay alive while playing, so tones are leaked
    // deliberately (a few tens of KB per turn at most) and the
    // typing clips are 'static.
    const SND_ASYNC: u32 = 0x0001;
    const SND_LOOP: u32 = 0x0008;
    const SND_MEMORY: u32 = 0x0004;
    #[link(name = "winmm")]
    extern "system" {
        fn PlaySoundW(psz_sound: *const u16, hmod: *mut std::ffi::c_void, fdw_sound: u32) -> i32;
    }
    let leaked: &'static [u8] = match TYPING_CLIPS.iter().find(|(clip, _)| std::ptr::eq(*clip, wav_bytes)) {
        Some((clip, _)) => clip,
        None => Box::leak(wav_bytes.to_vec().into_boxed_slice()),
    };
    let flags = SND_ASYNC | SND_MEMORY | if looping { SND_LOOP } else { 0 };
    unsafe {
        PlaySoundW(leaked.as_ptr() as *const u16, std::ptr::null_mut(), flags);
    }
}

#[cfg(windows)]
fn stop(_player: &Player) {
    #[link(name = "winmm")]
    extern "system" {
        fn PlaySoundW(psz_sound: *const u16, hmod: *mut std::ffi::c_void, fdw_sound: u32) -> i32;
    }
    unsafe {
        PlaySoundW(std::ptr::null(), std::ptr::null_mut(), 0);
    }
}

#[cfg(target_os = "macos")]
fn play(wav_bytes: &[u8], looping: bool, player: &Player) {
    // afplay needs a file; one temp path reused for every sound.
    let path = std::env::temp_dir().join("gev-sfx.wav");
    if std::fs::write(&path, wav_bytes).is_err() {
        return;
    }
    let spawn = |path: &std::path::Path| {
        std::process::Command::new("afplay")
            .arg(path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()
    };
    if !looping {
        *player.child.lock().unwrap() = spawn(&path);
        return;
    }
    // afplay has no loop flag: a thread replays it until stop()
    // bumps the generation and kills the current child. No shell.
    let generation = player.generation.load(Ordering::SeqCst);
    let player = player.clone();
    std::thread::spawn(move || loop {
        if player.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        let Some(child) = spawn(&path) else { return };
        let child_id = child.id();
        *player.child.lock().unwrap() = Some(child);
        loop {
            if player.generation.load(Ordering::SeqCst) != generation {
                return;
            }
            let exited = {
                let mut slot = player.child.lock().unwrap();
                match slot.as_mut() {
                    Some(current) if current.id() == child_id => {
                        matches!(current.try_wait(), Ok(Some(_)) | Err(_))
                    }
                    _ => return,
                }
            };
            if exited {
                let mut slot = player.child.lock().unwrap();
                if slot
                    .as_ref()
                    .is_some_and(|current| current.id() == child_id)
                {
                    *slot = None;
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
}

#[cfg(target_os = "linux")]
fn play(wav_bytes: &[u8], looping: bool, player: &Player) {
    use std::io::Write as _;
    for program in ["paplay", "aplay"] {
        let mut command = std::process::Command::new(program);
        if program == "aplay" {
            command.arg("-q");
        }
        let spawned = command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        if let Ok(mut child) = spawned {
            if let Some(mut stdin) = child.stdin.take() {
                let bytes = wav_bytes.to_vec();
                std::thread::spawn(move || {
                    loop {
                        if stdin.write_all(&bytes).is_err() {
                            break;
                        }
                        if !looping {
                            break;
                        }
                    }
                });
            }
            *player.child.lock().unwrap() = Some(child);
            return;
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn stop(player: &Player) {
    player.generation.fetch_add(1, Ordering::SeqCst);
    if let Some(mut child) = player.child.lock().unwrap().take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn play(_wav_bytes: &[u8], _looping: bool, _player: &Player) {}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn stop(_player: &Player) {}

/// Persist the `--sfx` / `--no-sfx` choice into ai.toml's top-level
/// `sfx` key, preserving the rest of the file. Best-effort: a write
/// failure warns on stderr and the run continues with the choice
/// applied for this invocation only.
pub(crate) fn persist(ai_path: &std::path::Path, on: bool) {
    let line = format!("sfx = \"{}\"", if on { "on" } else { "off" });
    let existing = std::fs::read_to_string(ai_path).unwrap_or_default();
    let mut replaced = false;
    let mut out: Vec<String> = Vec::new();
    let mut in_table = false;
    for raw in existing.lines() {
        let trimmed = raw.trim_start();
        if trimmed.starts_with('[') {
            in_table = true;
        }
        if !in_table && !replaced && trimmed.starts_with("sfx") {
            let after = trimmed[3..].trim_start();
            if after.starts_with('=') {
                out.push(line.clone());
                replaced = true;
                continue;
            }
        }
        out.push(raw.to_string());
    }
    if !replaced {
        out.insert(0, line);
    }
    let mut text = out.join("\n");
    text.push('\n');
    if let Err(error) = std::fs::write(ai_path, text) {
        eprintln!("gev: could not persist the sfx setting to {}: {error}", ai_path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(wav_bytes: &[u8]) -> i32 {
        wav_bytes[44..]
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]) as i32)
            .map(i32::abs)
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn synthesized_tones_are_valid_non_silent_wavs() {
        for (name, bytes) in [("tada", tada_wav()), ("error", error_wav())] {
            assert_eq!(&bytes[0..4], b"RIFF", "{name}");
            assert_eq!(&bytes[8..12], b"WAVE", "{name}");
            assert!(bytes.len() > 44, "{name} has samples");
            assert!(peak(&bytes) > 5_000, "{name} is audible");
            assert!(peak(&bytes) <= i16::MAX as i32, "{name} does not clip");
        }
        assert_ne!(tada_wav(), error_wav());
    }

    #[test]
    fn typing_clips_are_embedded() {
        let sizes: Vec<usize> = TYPING_CLIPS.iter().map(|(clip, _)| clip.len()).collect();
        assert_eq!(sizes, vec![96_044, 70_444, 54_444]);
        for (clip, _) in TYPING_CLIPS {
            assert_eq!(&clip[0..4], b"RIFF");
        }
    }

    #[test]
    fn persist_writes_and_replaces_the_top_level_key() {
        let dir = std::env::temp_dir().join(format!("gev-sfx-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ai.toml");
        std::fs::write(&path, "provider = \"x\"\n\n[[providers]]\nname = \"x\"\n").unwrap();
        persist(&path, true);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("sfx = \"on\"\n"), "{text}");
        assert!(text.contains("[[providers]]"), "{text}");
        persist(&path, false);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("sfx = \"off\"\n"), "{text}");
        assert_eq!(text.matches("sfx =").count(), 1, "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_sfx_never_starts_typing() {
        let mut sfx = Sfx::with_gate(false);
        sfx.observe(&Outcome::ExecutionStarted {
            execution_id: gev_ai::exec::ExecutionId(1),
            command: "true".to_string(),
        });
        assert!(sfx.typing_since.is_none());
        assert_eq!(sfx.running, 0);
    }
}
