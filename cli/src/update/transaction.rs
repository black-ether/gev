//! Durable installation intent and recovery lock ordering.

mod editor;
mod images;
mod live;
mod retained;
mod sweep;

pub(super) use sweep::{sweep_install, sweep_registry};

use super::{
    managed_config_root, parse_toml, read_limited, version_channel, Channel, Target, MAX_METADATA,
};
use crate::extensions::{
    checked_metadata, open_managed_file, registry_path, sidecar_lock, sync_managed_directory,
    update_registry_lock, RegistryClaim, UpdateRegistryLock,
};
use gev_ai::persist::{transact, LockGuard, TransactOpts};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const JOURNAL: &str = "update-in-progress.toml";
const INSTALL_LOCK: &str = ".gev-update.lock";

pub(super) use live::activate;
pub(crate) use live::install_command;
pub(super) use live::rollback;
pub(super) use editor::managed_registered;

pub(crate) struct InstallLock {
    root: PathBuf,
    _guard: LockGuard,
}

impl InstallLock {
    pub(super) fn acquire(root: &Path) -> Result<Self, String> {
        let root = root
            .canonicalize()
            .map_err(|e| format!("installation directory: {e}"))?;
        checked_metadata(&root, true).map_err(|e| format!("installation directory: {e}"))?;
        let guard =
            sidecar_lock(&root.join(INSTALL_LOCK), Duration::from_secs(2)).map_err(|e| {
                format!("cannot lock the managed installation (busy or not writable): {e}")
            })?;
        Ok(Self {
            root,
            _guard: guard,
        })
    }

    pub(super) fn require_idle(&self) -> Result<(), String> {
        require_idle(&self.root)
    }

    fn load(&self) -> Result<Option<Journal>, String> {
        let mut file = match open_managed_file(&self.root, JOURNAL) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("cannot open update journal: {e}")),
        };
        let journal: Journal =
            parse_toml(&read_limited(&mut file, MAX_METADATA, JOURNAL)?, JOURNAL)?;
        journal.validate()?;
        Ok(Some(journal))
    }

    /// Persist a phase transition before changing the associated live paths.
    /// The install lock encloses this write and all registry-side operations.
    fn save(&self, expected: Option<&Journal>, next: &Journal) -> Result<(), String> {
        next.validate()?;
        if !next.follows(expected) {
            return Err("invalid update journal transition".into());
        }
        let text =
            toml::to_string(next).map_err(|e| format!("cannot serialize update journal: {e}"))?;
        let opts = TransactOpts::default();
        #[cfg(unix)]
        let opts = opts.with_mode(0o600);
        transact(&self.root.join(JOURNAL), &opts, |current| {
            let current = current
                .map(|text| parse_toml::<Journal>(text.as_bytes(), JOURNAL))
                .transpose()?;
            if current.as_ref() != expected {
                return Err(
                    "update journal changed while its installation lock was held".to_owned(),
                );
            }
            Ok(Some(text))
        })
        .map_err(|e| format!("cannot persist update journal: {e}"))?;
        sync_managed_directory(&self.root)
            .map_err(|e| format!("cannot sync update journal directory: {e}"))
    }

    fn finish(&self, journal: &Journal) -> Result<(), String> {
        if !matches!(journal.phase, Phase::Committed | Phase::Restored)
            || self.load()?.as_ref() != Some(journal)
        {
            return Err("update journal must record a terminal phase before cleanup".into());
        }
        fs::remove_file(self.root.join(JOURNAL))
            .and_then(|()| sync_managed_directory(&self.root))
            .map_err(|e| format!("cannot remove completed update journal: {e}"))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Prepared,
    Applying,
    Restoring,
    Committed,
    Restored,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    schema: u32,
    id: String,
    phase: Phase,
    channel: Channel,
    target: String,
    config_root: PathBuf,
    before_version: Option<String>,
    after_version: String,
    registry_change: bool,
    #[serde(default)]
    production: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous: Option<retained::Previous>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    images: Option<images::ImagePlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    editor: Option<editor::EditorPlan>,
}

impl Journal {
    fn validate(&self) -> Result<(), String> {
        let allowed_version = |text: &str| {
            text.len() <= 64
                && Version::parse(text)
                    .ok()
                    .and_then(|version| version_channel(&version))
                    .is_some_and(|channel| {
                        self.channel == Channel::Dev || channel == Channel::Stable
                    })
        };
        if self.schema != 1
            || self.id.len() != 32
            || !self.id.bytes().all(|byte| byte.is_ascii_hexdigit())
            || self.target != Target::for_installation()?.triple
            || !self.config_root.is_absolute()
            || self
                .before_version
                .as_deref()
                .is_some_and(|version| !allowed_version(version))
            || !allowed_version(&self.after_version)
            || self
                .images
                .as_ref()
                .is_some_and(|images| images.has_before() != self.before_version.is_some())
            || (self.editor.is_some() && (!self.registry_change || self.images.is_none()))
            || (self.production && (!self.registry_change || self.images.is_none()))
            || self.previous.as_ref().is_some_and(|p| !self.production || !p.valid_for(self))
        {
            return Err("invalid update journal identity, version, or target".into());
        }
        Ok(())
    }

    fn follows(&self, prior: Option<&Self>) -> bool {
        let Some(prior) = prior else {
            return self.phase == Phase::Prepared;
        };
        let mut old = prior.clone();
        old.phase = self.phase;
        old == *self
            && matches!(
                (prior.phase, self.phase),
                (Phase::Prepared, Phase::Applying | Phase::Restored)
                    | (Phase::Applying, Phase::Restoring | Phase::Committed)
                    | (Phase::Restoring, Phase::Restored)
            )
    }
}

fn recovery_name() -> &'static str {
    if cfg!(windows) {
        "gev-recover.exe"
    } else {
        "gev-recover"
    }
}

fn require_idle(root: &Path) -> Result<(), String> {
    match fs::symlink_metadata(root.join(JOURNAL)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(format!(
            "an installation update is pending; run {:?} --recover",
            root.join(recovery_name())
        )),
        Err(e) => Err(format!("cannot check for an interrupted update: {e}")),
    }
}

/// Ordinary invocations check for a journal and retry pending retirements.
pub(crate) fn startup() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot locate gev: {e}"))?;
    if let Some(root) = exe.parent() {
        require_idle(root)?;
        retained::cleanup_at_startup(root);
    }
    Ok(())
}

fn recover_at(root: &Path, home: &Path) -> Result<bool, String> {
    let install = InstallLock::acquire(root)?;
    // The install lock is held: staging left by a killed predecessor in
    // this root is abandoned by construction and is swept before the
    // journal is read, whether or not a journal survives.
    sweep::sweep_install(&install.root);
    let Some(journal) = install.load()? else {
        return Ok(false);
    };
    let expected = managed_config_root(home, journal.channel)?;
    if journal.config_root.canonicalize().ok().as_ref() != Some(&expected) {
        return Err("update journal configuration root does not match its channel".into());
    }
    // Acquire the installation lock first. Existing extension operations
    // acquire only the registry lock and refuse a durable claim.
    let registry = if journal.registry_change {
        let path =
            registry_path(&expected, false).map_err(|e| format!("extension registry: {e}"))?;
        let lock = update_registry_lock(
            &path,
            RegistryClaim {
                id: journal.id.clone(),
                install_root: install.root.clone(),
            },
        )?;
        sweep::sweep_registry(&path);
        Some(lock)
    } else {
        None
    };
    recover_locked(&install, &journal, registry.as_ref())?;
    Ok(true)
}

fn recover_locked(
    install: &InstallLock,
    journal: &Journal,
    registry: Option<&UpdateRegistryLock>,
) -> Result<Phase, String> {
    reconcile_locked(install, journal, registry, |_| {})
}

fn reconcile_locked(
    install: &InstallLock,
    journal: &Journal,
    registry: Option<&UpdateRegistryLock>,
    boundary: impl Fn(&str),
) -> Result<Phase, String> {
    let mut terminal = journal.clone();
    let path = registry.map(UpdateRegistryLock::path);
    match journal.phase {
        Phase::Prepared => {
            if let Some(registry) = registry {
                registry.claim()?;
                boundary("claim-published");
            }
            if live::prepared_is_unchanged(install, journal, path)? {
                let mut applying = journal.clone();
                applying.phase = Phase::Applying;
                install.save(Some(journal), &applying)?;
                boundary("applying");
                terminal = images::recover_images(install, &applying, path, &boundary)?;
            } else {
                // No live move is permitted until Applying has been persisted.
                terminal.phase = Phase::Restored;
                install.save(Some(journal), &terminal)?;
            }
        }
        Phase::Applying | Phase::Restoring if journal.images.is_some() => {
            if let Some(registry) = registry {
                registry.require_claim()?;
            }
            terminal = images::recover_images(install, journal, path, &boundary)?;
        }
        Phase::Committed | Phase::Restored => {}
        _ => return Err("journal kept for recovery; no supported replacement plan".into()),
    }
    retained::finalize(install, &terminal, path, &boundary)?;
    if let Some(registry) = registry {
        registry.release()?;
        boundary("claim-released");
    }
    install.finish(&terminal)?;
    boundary("journal-removed");
    Ok(terminal.phase)
}

pub(crate) fn recover() -> i32 {
    let result = (|| {
        let exe =
            std::env::current_exe().map_err(|e| format!("cannot locate gev recovery: {e}"))?;
        let target = Target::for_installation()?;
        if exe
            .file_name()
            .is_none_or(|name| name != target.core && name != recovery_name())
        {
            return Err("run recovery from the installed gev or its recovery executable".into());
        }
        let root = exe.parent().ok_or("missing installation directory")?;
        // An unmanaged recovery probe must not leave a lock in its directory.
        match fs::symlink_metadata(root.join(JOURNAL)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(format!("cannot check update journal: {e}")),
            Ok(_) => {}
        }
        let home = gev_ai::paths::home_dir_with(&|key| std::env::var_os(key))
            .ok_or("cannot resolve the managed installation's home directory")?;
        recover_at(root, &home)
    })();
    match result {
        Ok(true) => {
            println!("Recovered the interrupted update.");
            0
        }
        Ok(false) => {
            println!("No interrupted update to recover.");
            0
        }
        Err(e) => {
            eprintln!("gev: recovery: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::Staging;
    use crate::update::InstallManifest;

    /// An A9.2-format journal (the retained index is the same
    /// document): full component set, companion seals present as
    /// plain tables, an editor plan, and a previous-generation
    /// reference. The A9.3b reader must accept it unchanged —
    /// rollback compatibility is verified, not assumed.
    fn a92_journal_text(root: &Path) -> String {
        let target = Target::for_installation().unwrap();
        let config = root.join(".config/gev");
        let seal = |bytes: u64, fill: &str| {
            format!("bytes = {bytes}\nsha256 = \"{fill}\"")
        };
        let inventory = |side: &str, fill: &str| {
            format!(
                "[images.{side}.core]\n{}\n[images.{side}.companion]\n{}\n[images.{side}.marker]\n{}\n",
                seal(10, &fill.repeat(32)),
                seal(20, &fill.repeat(32)),
                seal(30, &fill.repeat(32)),
            )
        };
        let registration = |side: &str, fill: &str| {
            format!(
                "[editor.{side}.manifest]\n{}\n[editor.{side}.executable]\n{}\n",
                seal(40, &fill.repeat(32)),
                seal(50, &fill.repeat(32)),
            )
        };
        format!(
            "schema = 1\nid = \"{}\"\nphase = \"committed\"\nchannel = \"stable\"\n\
             target = \"{}\"\nconfig_root = \"{}\"\nbefore_version = \"0.1.0\"\n\
             after_version = \"0.1.1\"\nregistry_change = true\nproduction = true\n\
             [previous]\nid = \"{}\"\nversion = \"0.1.0\"\n{}{}{}{}",
            "aa".repeat(16),
            target.triple,
            config.to_str().unwrap().replace('\\', "\\\\"),
            "bb".repeat(16),
            inventory("before", "11"),
            inventory("after", "22"),
            registration("before", "33"),
            registration("after", "44"),
        )
    }

    #[test]
    fn a92_journal_and_retained_index_parse_unchanged() {
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let home = Staging::new(&temp, "a92-journal-compat").unwrap();
        let root = home.path().join("install");
        fs::create_dir(&root).unwrap();
        let text = a92_journal_text(home.path());
        // As the live journal.
        fs::write(root.join(JOURNAL), &text).unwrap();
        let install = InstallLock::acquire(&root).unwrap();
        let journal = install.load().unwrap().unwrap();
        assert_eq!(journal.phase, Phase::Committed);
        assert!(journal.images.as_ref().unwrap().has_before());
        assert!(journal.editor.is_some());
        drop(install);
        // As the retained previous-generation index.
        fs::remove_file(root.join(JOURNAL)).unwrap();
        let backup = root.join("backup");
        fs::create_dir(&backup).unwrap();
        fs::write(backup.join("previous.toml"), &text).unwrap();
        let retained = retained::load(&root).unwrap().unwrap();
        assert_eq!(retained.id, journal.id);
        assert_eq!(retained.after_version, "0.1.1");
    }

    #[test]
    fn a92_manifest_describes_the_full_set() {
        let target = Target::for_installation().unwrap();
        let text = format!(
            "channel = \"stable\"\nversion = \"0.1.0\"\ntarget = \"{}\"\n\
             config_root = \"/tmp/gev\"\nfiles = [\"{}\", \"{}\"]\neditor_package = \"gev-editor\"\n",
            target.triple, target.core, target.companion
        );
        let manifest: InstallManifest = parse_toml(text.as_bytes(), "manifest").unwrap();
        assert!(manifest.set_is_valid(target));
        assert!(manifest.has_companion(target));
        assert!(manifest.has_editor());
    }

    #[test]
    fn durable_phase_progress_and_registry_recovery() {
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let home = Staging::new(&temp, "managed-journal-test").unwrap();
        let home = home.path();
        let root = home.join("install");
        fs::create_dir(&root).unwrap();
        let config = home.join(".config/gev");
        let registry = registry_path(&config, true).unwrap();
        let install = InstallLock::acquire(&root).unwrap();
        let mut journal = Journal {
            schema: 1,
            id: "1".repeat(32),
            phase: Phase::Prepared,
            channel: Channel::Stable,
            target: Target::for_installation().unwrap().triple.to_owned(),
            config_root: config,
            before_version: Some("0.1.0".into()),
            after_version: "0.2.0".into(),
            registry_change: true,
            production: false,
            previous: None,
            images: None,
            editor: None,
        };
        assert!(install.require_idle().is_ok());
        let mut invalid = journal.clone();
        invalid.phase = Phase::Committed;
        assert!(install.save(None, &invalid).is_err());
        install.save(None, &journal).unwrap();
        assert!(install.require_idle().is_err());
        assert_eq!(install.load().unwrap().unwrap(), journal);
        let claim = RegistryClaim {
            id: journal.id.clone(),
            install_root: install.root.clone(),
        };
        let lock = update_registry_lock(&registry, claim.clone()).unwrap();
        lock.claim().unwrap();
        drop(lock); // As if a process lost the OS lock.
        assert!(update_registry_lock(
            &registry,
            RegistryClaim {
                id: "2".repeat(32),
                install_root: install.root.clone(),
            }
        )
        .err()
        .unwrap()
        .contains("another interrupted update"));

        let prepared = journal.clone();
        journal.phase = Phase::Applying;
        install.save(Some(&prepared), &journal).unwrap();
        drop(install);
        assert!(recover_at(&root, home)
            .unwrap_err()
            .contains("journal kept"));
        let install = InstallLock::acquire(&root).unwrap();
        assert_eq!(install.load().unwrap().unwrap(), journal);
        // Isolate the other crash case, before Applying was published.
        fs::remove_file(root.join(JOURNAL)).unwrap();
        install.save(None, &prepared).unwrap();
        drop(install);
        assert!(recover_at(&root, home).unwrap());
        assert!(!recover_at(&root, home).unwrap());
        let other = update_registry_lock(
            &registry,
            RegistryClaim {
                id: "2".repeat(32),
                install_root: root,
            },
        )
        .unwrap();
        other.claim().unwrap();
        other.release().unwrap();
    }
}
