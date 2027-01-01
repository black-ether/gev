//! CLI sound effects: one typing clip per command execution
//! (played once, never looped), a soft ping on a cadence while
//! a command outlasts its clip, a synthesized "tada" fanfare on
//! the final answer, and a synthesized error tone on a failed
//! command or a failed turn.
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
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::sync::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Jojo's typing clips: 16 kHz mono 16-bit WAV. One is picked at
/// random for each command execution and played exactly once.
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

/// Git clips (16 kHz mono like the typing clips): synthesized
/// launch rumble for `git push` (replaced a CC BY-NC freesound
/// clip, 2027-01-01), CC0 freesound success chime for
/// `git commit`. Played instead of a typing clip.
const GIT_PUSH_CLIP: (&[u8], Duration) = (
    include_bytes!("../assets/sfx/git-push-missile.wav"),
    Duration::from_millis(1_700),
);
const GIT_COMMIT_CLIP: (&[u8], Duration) = (
    include_bytes!("../assets/sfx/git-commit-success.wav"),
    Duration::from_millis(420),
);

const SAMPLE_RATE: u32 = 16_000;
const TADA_LEN: Duration = Duration::from_millis(850);
const ERROR_LEN: Duration = Duration::from_millis(380);
/// Still-waiting ping: first one this long after the typing
/// clip ends, then on this cadence while a command runs.
const WAITING_PING_GAP: Duration = Duration::from_millis(400);
const WAITING_PING_INTERVAL: Duration = Duration::from_millis(2_500);

/// One turn's sound state. Construct with the resolved setting;
/// disabled or non-terminal means every method is a no-op.
pub(crate) struct Sfx {
    enabled: bool,
    /// Commands currently executing; shared with the waiting-
    /// ping thread, which stops when this reaches zero.
    running: Arc<AtomicUsize>,
    /// Bumped to cancel a waiting-ping thread (new clip, batch
    /// drained, turn over).
    generation: Arc<AtomicU64>,
    /// When the currently playing sound (typing clip or error
    /// tone) ends, so the tada can wait for it instead of
    /// cutting it off.
    sound_until: Option<Instant>,
    player: Player,
}

impl Sfx {
    pub(crate) fn new(setting_on: bool) -> Sfx {
        Sfx {
            enabled: setting_on && std::io::stderr().is_terminal(),
            running: Arc::new(AtomicUsize::new(0)),
            generation: Arc::new(AtomicU64::new(0)),
            sound_until: None,
            player: Player::default(),
        }
    }

    /// Test constructor: explicit gate, no terminal probe.
    #[cfg(test)]
    fn with_gate(enabled: bool) -> Sfx {
        Sfx {
            enabled,
            running: Arc::new(AtomicUsize::new(0)),
            generation: Arc::new(AtomicU64::new(0)),
            sound_until: None,
            player: Player::default(),
        }
    }

    pub(crate) fn observe(&mut self, outcome: &Outcome) {
        if !self.enabled {
            return;
        }
        match outcome {
            Outcome::ExecutionStarted { command, .. } => {
                // One clip per command, played once. A long
                // command does not loop it; parallel starts
                // replace the clip (single-channel playback).
                // git push / git commit get their own clips.
                self.running.fetch_add(1, Ordering::SeqCst);
                let (clip, len) = clip_for_command(command);
                self.sound_until = Some(Instant::now() + len);
                self.player.play_once(clip);
                self.schedule_waiting_pings(len);
            }
            Outcome::ExecutionCompleted { result, .. } => {
                let was_running = self.running.load(Ordering::SeqCst);
                self.running.store(was_running.saturating_sub(1), Ordering::SeqCst);
                if was_running <= 1 {
                    // Batch drained: no more waiting pings.
                    self.generation.fetch_add(1, Ordering::SeqCst);
                }
                if execution_failed(&result.outcome, result.exit_code, &result.cleanup) {
                    self.play_error();
                }
            }
            Outcome::ExecutionRefused { .. } => {
                self.play_error();
            }
            _ => {}
        }
    }

    /// After the typing clip ends, ping softly every
    /// WAITING_PING_INTERVAL while any command is still
    /// running. A new clip, a drained batch, or the turn
    /// ending bumps the generation and cancels this thread.
    fn schedule_waiting_pings(&mut self, clip_len: Duration) {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let counter = self.generation.clone();
        let running = self.running.clone();
        let player = self.player.clone();
        std::thread::spawn(move || {
            std::thread::sleep(clip_len + WAITING_PING_GAP);
            loop {
                if counter.load(Ordering::SeqCst) != generation
                    || running.load(Ordering::SeqCst) == 0
                {
                    return;
                }
                player.play_once(&ping_wav());
                std::thread::sleep(WAITING_PING_INTERVAL);
            }
        });
    }

    fn play_error(&mut self) {
        self.sound_until = Some(Instant::now() + ERROR_LEN);
        self.player.play_once(&error_wav());
    }

    fn sound_remaining(&self) -> Duration {
        match self.sound_until {
            Some(until) => until.saturating_duration_since(Instant::now()),
            None => Duration::ZERO,
        }
    }

    /// Turn over. Success: the current sound (typing clip or
    /// error tone) plays through, then the tada. Failure: error
    /// tone immediately. Interrupted: silence.
    /// `wait` blocks until the sequence has played — required in
    /// one-shot mode, where process exit would otherwise cut the
    /// tada off; chat loops pass `false` and a thread sequences it.
    pub(crate) fn finish(&mut self, success: bool, interrupted: bool, wait: bool) {
        if !self.enabled {
            return;
        }
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.running.store(0, Ordering::SeqCst);
        let remaining = self.sound_remaining();
        self.sound_until = None;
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
        // A sound is still playing: tada follows it.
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
        self.generation.fetch_add(1, Ordering::SeqCst);
        if self.sound_until.is_some() {
            self.player.stop();
        }
    }
}

/// Play one preview clip immediately (used when the settings page turns
/// sound effects on). Every playback failure stays silent like the rest
/// of this module.
pub(crate) fn preview_clip() {
    let (clip, _) = pick_clip();
    Player::default().play_once(clip);
}

/// The clip for one command execution: git push / git commit
/// get their own, everything else a random typing clip.
fn clip_for_command(command: &str) -> (&'static [u8], Duration) {
    match git_subcommand(command) {
        Some("push") => GIT_PUSH_CLIP,
        Some("commit") => GIT_COMMIT_CLIP,
        _ => pick_clip(),
    }
}

/// Detect a `git push` / `git commit` invocation in a shell
/// command string. `git` must sit at a command position (start
/// of the string or after `;`, `&`, `|`, `(`, or a newline),
/// optionally behind `VAR=value` assignments; git's global
/// options (`-C dir`, `-c k=v`, `--git-dir=...`, flags) are
/// skipped to reach the subcommand. Best-effort: a quoted
/// string containing `&& git push` can false-positive.
fn git_subcommand(command: &str) -> Option<&str> {
    // Tokenize on whitespace and shell separators, remembering
    // which tokens start a command.
    let mut tokens: Vec<(&str, bool)> = Vec::new();
    let mut command_position = true;
    let mut start: Option<usize> = None;
    for (i, c) in command.char_indices() {
        if c.is_whitespace() || ";|&()".contains(c) {
            if let Some(begin) = start.take() {
                tokens.push((&command[begin..i], command_position));
                command_position = false;
            }
            if ";|&(
".contains(c) {
                command_position = true;
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(begin) = start {
        tokens.push((&command[begin..], command_position));
    }

    let mut i = 0;
    while i < tokens.len() {
        let (token, at_command) = tokens[i];
        i += 1;
        if !at_command {
            continue;
        }
        // Skip leading VAR=value assignments.
        let mut token = token;
        while is_env_assignment(token) && i < tokens.len() {
            token = tokens[i].0;
            i += 1;
        }
        let program = token
            .trim_matches(|c| c == '"' || c == '\'')
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(token)
            .to_ascii_lowercase();
        if program != "git" && program != "git.exe" {
            continue;
        }
        // Skip git global options to reach the subcommand.
        while i < tokens.len() {
            let arg = tokens[i].0;
            i += 1;
            if matches!(arg, "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--exec-path") {
                i += 1; // skip the option's value
            } else if arg.starts_with('-') {
                continue;
            } else if arg == "push" || arg == "commit" {
                return Some(if arg == "push" { "push" } else { "commit" });
            } else {
                break;
            }
        }
    }
    None
}

fn is_env_assignment(token: &str) -> bool {
    match token.split_once('=') {
        Some((name, _)) => {
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !name.chars().next().is_some_and(|c| c.is_ascii_digit())
        }
        None => false,
    }
}

/// A command failed unless it exited 0 with cleanup complete
/// (the same rule the session layer uses for ToolStatus).
/// Cancellation is not a failure: interrupting stays silent.
fn execution_failed(outcome: &str, exit_code: Option<i32>, cleanup: &str) -> bool {
    outcome != "cancelled"
        && !(outcome == "exited" && exit_code == Some(0) && cleanup == "complete")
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

/// Still-waiting ping: soft 880 Hz with a faint octave,
/// fast decay, quieter than every other sound.
fn ping_wav() -> Vec<u8> {
    let count = (SAMPLE_RATE as f32 * 0.35) as usize;
    let mut samples = Vec::with_capacity(count);
    for i in 0..count {
        let t = i as f32 / SAMPLE_RATE as f32;
        let envelope = (-9.0 * t).exp();
        let phase = std::f32::consts::TAU * 880.0 * t;
        let value = phase.sin() + 0.29 * (2.0 * phase).sin();
        samples.push((value / 1.29 * 0.20 * envelope * i16::MAX as f32) as i16);
    }
    wav(&samples)
}

// ---- Playback --------------------------------------------------------

/// Play the scheduled notification to completion, independently of interactive SFX.
pub(crate) fn play_scheduled_tada() -> Result<(), &'static str> {
    play_scheduled(&tada_wav())
}

#[cfg(windows)]
fn play_scheduled(wav_bytes: &[u8]) -> Result<(), &'static str> {
    const SND_NODEFAULT: u32 = 0x0002;
    const SND_MEMORY: u32 = 0x0004;
    // With no SND_ASYNC flag, the borrowed WAV stays live through playback.
    let played = unsafe {
        PlaySoundW(wav_bytes.as_ptr().cast(), std::ptr::null_mut(), SND_MEMORY | SND_NODEFAULT)
    };
    if played == 0 {
        return Err("sound playback failed");
    }
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn play_scheduled(wav_bytes: &[u8]) -> Result<(), &'static str> {
    use std::fs::OpenOptions;
    use std::io::Write;

    let id = gev_ai::ailog::new_session_id();
    let path = std::env::temp_dir().join(format!("gev-tada-{id}.wav"));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&path)
        .map_err(|_| "could not create temporary sound file")?;
    let written = file.write_all(wav_bytes).map_err(|_| "could not write temporary sound file");
    drop(file);
    let result = written.and_then(|()| play_scheduled_file(&path));
    let _ = std::fs::remove_file(&path);
    result
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn play_scheduled_file(path: &std::path::Path) -> Result<(), &'static str> {
    use std::io::ErrorKind;
    use std::process::{Command, Stdio};

    #[cfg(target_os = "macos")]
    let players = ["afplay"];
    #[cfg(target_os = "linux")]
    let players = ["paplay", "aplay"];

    for program in players {
        let mut child = match Command::new(program)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(_) => return Err("could not start audio player"),
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        let reason = loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(_)) => return Err("audio player failed"),
                Err(_) => break "could not wait for audio player",
                Ok(None) => {}
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break "audio playback timed out";
            }
            std::thread::sleep(remaining.min(Duration::from_millis(20)));
        };
        let _ = child.kill();
        let _ = child.wait();
        return Err(reason);
    }
    Err("audio player not found")
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn play_scheduled(_wav_bytes: &[u8]) -> Result<(), &'static str> {
    Err("scheduled audio playback is unavailable")
}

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
        play(wav_bytes, self);
    }

    fn stop(&self) {
        stop(self);
    }
}

#[cfg(windows)]
#[link(name = "winmm")]
extern "system" {
    fn PlaySoundW(psz_sound: *const u16, hmod: *mut std::ffi::c_void, fdw_sound: u32) -> i32;
}

#[cfg(windows)]
fn play(wav_bytes: &[u8], _player: &Player) {
    // PlaySoundW is single-channel and asynchronous with SND_MEMORY;
    // the buffer must stay alive while playing, so tones are leaked
    // deliberately (a few tens of KB per turn at most) and the
    // typing clips are 'static.
    const SND_ASYNC: u32 = 0x0001;
    const SND_MEMORY: u32 = 0x0004;
    let leaked: &'static [u8] = match TYPING_CLIPS
        .iter()
        .chain([&GIT_PUSH_CLIP, &GIT_COMMIT_CLIP])
        .find(|(clip, _)| *clip == wav_bytes)
    {
        Some((clip, _)) => clip,
        None => Box::leak(wav_bytes.to_vec().into_boxed_slice()),
    };
    let flags = SND_ASYNC | SND_MEMORY;
    unsafe {
        PlaySoundW(leaked.as_ptr() as *const u16, std::ptr::null_mut(), flags);
    }
}

#[cfg(windows)]
fn stop(_player: &Player) {
    unsafe {
        PlaySoundW(std::ptr::null(), std::ptr::null_mut(), 0);
    }
}

#[cfg(target_os = "macos")]
fn play(wav_bytes: &[u8], player: &Player) {
    // afplay needs a file; one temp path reused for every sound.
    let path = std::env::temp_dir().join("gev-sfx.wav");
    if std::fs::write(&path, wav_bytes).is_err() {
        return;
    }
    *player.child.lock().unwrap() = std::process::Command::new("afplay")
        .arg(&path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok();
}

#[cfg(target_os = "linux")]
fn play(wav_bytes: &[u8], player: &Player) {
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
                    let _ = stdin.write_all(&bytes);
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
fn play(_wav_bytes: &[u8], _player: &Player) {}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn stop(_player: &Player) {}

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
        for (name, bytes) in [("tada", tada_wav()), ("error", error_wav()), ("ping", ping_wav())] {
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
    fn execution_failed_matches_tool_status_rule() {
        assert!(!execution_failed("exited", Some(0), "complete"));
        assert!(execution_failed("exited", Some(1), "complete"));
        assert!(execution_failed("exited", Some(0), "failed"));
        assert!(execution_failed("timed_out", None, "complete"));
        assert!(execution_failed("spawn_failed", None, "complete"));
        assert!(!execution_failed("cancelled", None, "complete"));
    }

    #[test]
    fn git_subcommand_detects_push_and_commit() {
        assert_eq!(git_subcommand("git push origin main"), Some("push"));
        assert_eq!(git_subcommand("git commit -m fix"), Some("commit"));
        assert_eq!(git_subcommand("git -C repo push"), Some("push"));
        assert_eq!(git_subcommand("git -c user.name=x commit"), Some("commit"));
        assert_eq!(git_subcommand("cd repo && git push"), Some("push"));
        assert_eq!(git_subcommand("git status; git commit -am wip"), Some("commit"));
        assert_eq!(git_subcommand("git.exe push"), Some("push"));
        assert_eq!(git_subcommand("GIT_TRACE=1 git push"), Some("push"));
        assert_eq!(git_subcommand("echo git push"), None);
        assert_eq!(git_subcommand("git status"), None);
        assert_eq!(git_subcommand("cargo test"), None);
    }

    #[test]
    fn clip_for_command_picks_git_clips_without_running_git() {
        // Selection is pure string matching at execution start,
        // so it can be verified with no real commit or push.
        let (clip, len) = clip_for_command("git push origin main");
        assert_eq!(clip, GIT_PUSH_CLIP.0);
        assert_eq!(len, Duration::from_millis(1_700));
        let (clip, len) = clip_for_command("git commit -m fix");
        assert_eq!(clip, GIT_COMMIT_CLIP.0);
        assert_eq!(len, Duration::from_millis(420));
        let (clip, _) = clip_for_command("cargo test");
        assert!(TYPING_CLIPS.iter().any(|(typing, _)| clip == *typing));
    }

    #[test]
    fn git_clips_are_embedded() {
        for (clip, _) in [GIT_PUSH_CLIP, GIT_COMMIT_CLIP] {
            assert_eq!(&clip[0..4], b"RIFF");
            assert!(clip.len() > 44);
        }
    }

    #[test]
    fn disabled_sfx_never_starts_typing() {
        let mut sfx = Sfx::with_gate(false);
        sfx.observe(&Outcome::ExecutionStarted {
            execution_id: gev_ai::exec::ExecutionId(1),
            command: "true".to_string(),
        });
        assert!(sfx.sound_until.is_none());
    }
}
