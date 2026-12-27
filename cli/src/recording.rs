//! Recording policy and lifetime for the CLI's embedded driver.
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use gev_ai::ailog::{self, ConfiguredLogDir, RecordingClose, RecordingStatus};
use gev_ai::client::{AiConfig, KeyResolution};
use gev_ai::context::HostPromptKind;
use gev_ai::session::Session;

use crate::diagnostics::{Diagnostics, FlushWindow};
use crate::session_driver::LogSetting;

const DIRECTORY_GUIDANCE: &str = "no log directory could be resolved (set log_dir in ai.toml, GEV_AI_LOG_DIR, or a home directory for ~/.gev/sessions)";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Setting {
    Off,
    MissingDirectory { explicit: bool },
    Directory { path: PathBuf, explicit: bool },
}

/// The sessions root recording resolves: `GEV_AI_LOG_DIR` → configured
/// `log_dir` → `~/.gev/sessions`; an explicitly empty `log_dir` falls
/// through for CLI requested recording.
pub(crate) fn sessions_root_with(
    configured: Option<&str>,
    get: &dyn Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    match ailog::configured_log_dir_with(configured, get) {
        ConfiguredLogDir::Override(path) => Some(path),
        ConfiguredLogDir::Disabled | ConfiguredLogDir::Unspecified => {
            gev_ai::paths::sessions_dir_with(get)
        }
    }
}

impl Setting {
    pub(crate) fn resolve(
        cfg: &AiConfig,
        kind: HostPromptKind,
        explicit: bool,
        configured: Option<&str>,
        get: &dyn Fn(&str) -> Option<OsString>,
    ) -> Self {
        if !explicit && !(kind == HostPromptKind::Cli && cfg.capabilities.shell) {
            return Self::Off;
        }
        match sessions_root_with(configured, get) {
            Some(path) => Self::Directory { path, explicit },
            None => Self::MissingDirectory { explicit },
        }
    }
}

pub(crate) struct Recording {
    setting: Setting,
    close: Option<RecordingClose>,
    explicit: bool,
    warned: bool,
    #[cfg(test)]
    pub(crate) fault: Option<ailog::RecordingFault>,
}

impl Recording {
    pub(crate) fn new(setting: Setting) -> Self {
        let explicit = match &setting {
            Setting::Off => false,
            Setting::MissingDirectory { explicit } | Setting::Directory { explicit, .. } => {
                *explicit
            }
        };
        Self {
            setting,
            close: None,
            explicit,
            warned: false,
            #[cfg(test)]
            fault: None,
        }
    }

    pub(crate) fn attach(&mut self, session: &mut Session, sink: Option<&Diagnostics>) {
        match std::mem::replace(&mut self.setting, Setting::Off) {
            Setting::Off => {}
            Setting::MissingDirectory { .. } => self.warn(sink, DIRECTORY_GUIDANCE),
            Setting::Directory { path, .. } => {
                let produce = || {
                    let key = logging_key(session);
                    if !matches!(key, KeyResolution::Key(_) | KeyResolution::NoKey) {
                        return None;
                    }
                    Some(start_record(session, &path.to_string_lossy(), key))
                };
                #[cfg(test)]
                let created = match self.fault.take() {
                    Some(fault) => {
                        ailog::bootstrap_recording_fixture(&path, session.id(), fault, produce)
                    }
                    None => ailog::bootstrap_embedded_logger(&path, session.id(), produce),
                };
                #[cfg(not(test))]
                let created = ailog::bootstrap_embedded_logger(&path, session.id(), produce);
                let Some((log, close)) = created else {
                    self.warn(sink, "the private research log could not be created");
                    return;
                };
                if session.attach_logger(log.clone()).is_err() {
                    self.warn(sink, "the research logger could not be attached");
                    close.begin_close();
                } else {
                    session.enable_state_persistence();
                }
                self.close = Some(close);
            }
        }
    }

    pub(crate) fn sample(&mut self, session: &Session, sink: Option<&Diagnostics>) {
        if self.close.is_some() && session.logger().is_some_and(|log| log.log_errors() != 0) {
            self.warn(sink, "the research log is incomplete");
        }
    }

    #[cfg(test)]
    pub(crate) fn take_close(&mut self) -> Option<RecordingClose> {
        self.close.take()
    }

    pub(crate) fn seal(&self) {
        if let Some(close) = &self.close {
            close.begin_close();
        }
    }

    fn warn(&mut self, sink: Option<&Diagnostics>, cause: &'static str) {
        if std::mem::replace(&mut self.warned, true) {
            return;
        }
        if let Some(sink) = sink {
            let label = if self.explicit { "--log" } else { "recording" };
            let impact = if cause == "the research log is incomplete" {
                ""
            } else {
                " — asking without logging"
            };
            sink.submit(&format!("gev: {label}: {cause}{impact}\n"));
        }
    }
}

pub(crate) struct FinalIo {
    pub(crate) elapsed: Duration,
    pub(crate) diagnostics: bool,
    pub(crate) recording: Option<RecordingStatus>,
    #[cfg(test)]
    pub(crate) recording_wait: Duration,
}

/// Both queues are closed before the first wait. Zero remaining still allows
/// a ready acknowledgement to be observed by either receiver.
impl Recording {
    pub(crate) fn finish(
        &mut self,
        session: &Session,
        sink: Option<Diagnostics>,
        warning: Option<String>,
        window: FlushWindow,
    ) -> FinalIo {
        self.seal();
        self.sample(session, sink.as_ref());
        let receipt = sink.and_then(|sink| sink.begin_close(warning));
        let diagnostics = receipt.is_some_and(|receipt| receipt.wait(window.remaining()));
        let remaining = window.remaining();
        let recording = self.close.take().map(|close| close.wait(remaining));
        FinalIo {
            elapsed: window.0.elapsed(),
            diagnostics,
            recording,
            #[cfg(test)]
            recording_wait: remaining,
        }
    }
}

fn logging_key(session: &Session) -> KeyResolution {
    gev_ai::client::resolve_key_live(
        session.config().expect("the driver installs a config"),
        session.credential_store().map(|store| &**store),
    )
}

/// Append to an existing session directory's recording (resume): the
/// logger opens the same `events.jsonl` and emits `session_resumed`.
/// Returns `None` after warning on stderr when the log cannot be opened,
/// so state saving still continues in the pinned session dir.
pub(crate) fn attach_existing(session: &mut Session, dir: &std::path::Path) -> Option<std::sync::Arc<ailog::AiLogger>> {
    let Some(logger) = ailog::AiLogger::open_existing_with_title(dir, session.id(), session.title()) else {
        eprintln!(
            "gev: recording: the session log in {} could not be opened — resuming without logging",
            dir.display()
        );
        return None;
    };
    if let KeyResolution::Key(key) = logging_key(session) {
        logger.add_secret(Some(&key));
    }
    if let Err(refusal) = session.attach_logger(logger.clone()) {
        eprintln!(
            "gev: recording: the session log could not be attached ({refusal}) — resuming without logging"
        );
        return None;
    }
    logger.session_resumed();
    Some(logger)
}

fn start_record(
    session: &Session,
    label: &str,
    resolution: KeyResolution,
) -> (Vec<Option<String>>, serde_json::Value) {
    let key = resolution.into_key();
    let record = ailog::session_start_record(
        session.config().expect("the driver installs a config"),
        env!("CARGO_PKG_VERSION"),
        key.is_some(),
        label,
        serde_json::json!({"host": "gev-cli", "title": session.title()}),
    );
    (vec![key], record)
}

/// The daemon keeps its synchronous recording and retained Session semantics.
pub(crate) fn attach_cli_logger(session: &mut Session, logging: &LogSetting) -> Option<String> {
    let (dir, label) = match logging {
        LogSetting::Off => return None,
        LogSetting::MissingDirectory => {
            return Some(format!(
                "gev: --log: {DIRECTORY_GUIDANCE} — asking without logging"
            ));
        }
        LogSetting::Directory { path, label } => (path, label),
    };
    let Some(logger) = ailog::bootstrap_logger(dir, session.id(), || {
        start_record(session, label, logging_key(session))
    }) else {
        return Some(format!(
            "gev: --log: the log directory {label} could not be created — asking without logging"
        ));
    };
    if let Err(refusal) = session.attach_logger(logger) {
        return Some(format!(
            "gev: --log: the research logger could not be attached ({refusal}) — asking without logging"
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_uses_effective_shell_and_explicit_intent() {
        let home = PathBuf::from("fixture-home");
        let default = home.join(".gev").join("sessions");
        let toml = PathBuf::from("toml");
        let env = PathBuf::from("environment");
        for kind in [HostPromptKind::Cli, HostPromptKind::CliCommand] {
            for shell in [false, true] {
                {
                    let mut cfg = AiConfig::default();
                    cfg.capabilities.shell = shell;
                    for explicit in [false, true] {
                        for configured in [None, Some(" "), Some(" toml ")] {
                            for override_dir in [None, Some(" "), Some(" environment ")] {
                                let get = |name: &str| match name {
                                    "HOME" | "USERPROFILE" => Some(home.as_os_str().into()),
                                    "GEV_AI_LOG_DIR" => override_dir.map(Into::into),
                                    "GEV_CONFIG_DIR" => {
                                        panic!("recording uses the home, not config root")
                                    }
                                    _ => None,
                                };
                                let expected =
                                    if !explicit && !(shell && kind == HostPromptKind::Cli) {
                                        Setting::Off
                                    } else if override_dir == Some(" environment ") {
                                        Setting::Directory {
                                            path: env.clone(),
                                            explicit,
                                        }
                                    } else {
                                        match configured {
                                            None | Some(" ") => Setting::Directory {
                                                path: default.clone(),
                                                explicit,
                                            },
                                            Some(_) => Setting::Directory {
                                                path: toml.clone(),
                                                explicit,
                                            },
                                        }
                                    };
                                assert_eq!(
                                    Setting::resolve(&cfg, kind, explicit, configured, &get),
                                    expected
                                );
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(
            Setting::resolve(
                &AiConfig::default(),
                HostPromptKind::Cli,
                false,
                None,
                &|_| panic!("off must not look up a destination")
            ),
            Setting::Off,
        );
        assert_eq!(
            Setting::resolve(
                &AiConfig::default(),
                HostPromptKind::Cli,
                true,
                None,
                &|_| None
            ),
            Setting::MissingDirectory { explicit: true },
        );
    }

    #[test]
    fn shell_enabled_cli_ask_ignores_empty_config_and_env_and_falls_through() {
        let home = PathBuf::from("fixture-home");
        let sessions = home.join(".gev").join("sessions");
        let mut cfg = AiConfig::default();
        cfg.capabilities.shell = true;
        let get = |name: &str| match name {
            "HOME" | "USERPROFILE" => Some(home.as_os_str().into()),
            "GEV_AI_LOG_DIR" => Some(OsString::from("  ")),
            _ => None,
        };
        assert_eq!(
            Setting::resolve(&cfg, HostPromptKind::Cli, false, Some(""), &get),
            Setting::Directory {
                path: sessions.clone(),
                explicit: false,
            },
        );
        assert_eq!(
            Setting::resolve(&cfg, HostPromptKind::Cli, false, Some("  "), &get),
            Setting::Directory {
                path: sessions.clone(),
                explicit: false,
            },
        );
        // An explicit --log request falls through the same way.
        assert_eq!(
            Setting::resolve(&cfg, HostPromptKind::Cli, true, Some(""), &get),
            Setting::Directory {
                path: sessions.clone(),
                explicit: true,
            },
        );
        // Non-empty config and environment destinations still win.
        let config = PathBuf::from("toml");
        assert_eq!(
            Setting::resolve(&cfg, HostPromptKind::Cli, false, Some(" toml "), &get),
            Setting::Directory {
                path: config,
                explicit: false,
            },
        );
        let env = PathBuf::from("environment");
        let env_get = |name: &str| match name {
            "HOME" | "USERPROFILE" => Some(home.as_os_str().into()),
            "GEV_AI_LOG_DIR" => Some(OsString::from(" environment ")),
            _ => None,
        };
        assert_eq!(
            Setting::resolve(&cfg, HostPromptKind::Cli, false, Some(" toml "), &env_get),
            Setting::Directory {
                path: env,
                explicit: false,
            },
        );
        // With no home directory, the default path warns instead of turning Off.
        assert_eq!(
            Setting::resolve(&cfg, HostPromptKind::Cli, false, Some(""), &|_| None),
            Setting::MissingDirectory { explicit: false },
        );
    }
}
