//! Journal-bound binary reconciliation.

use super::{InstallLock, Journal, Phase};
use crate::extensions::{checked_metadata, open_managed_file, publish_managed, Staging};
use crate::update::{
    archive::MAX_EXECUTABLE, parse_toml, read_limited, seal::FileSeal, InstallManifest, Target,
    MANIFEST, MAX_METADATA,
};
use gev_ai::persist::{transact_bytes, TransactOpts};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ImagePlan {
    before: Option<Inventory>,
    after: Inventory,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    core: FileSeal,
    /// The companion is in this image's component set exactly when a
    /// seal is present (A9.3b). A9.2-era inventories always carry the
    /// field, so they parse unchanged; a set without the companion
    /// omits it, which only A9.3b readers produce or consume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    companion: Option<FileSeal>,
    marker: FileSeal,
}

impl Inventory {
    fn read(root: &Path, target: Target, companion: bool) -> Result<Self, String> {
        let read = |name| {
            FileSeal::read_executable(root, name)
                .map_err(|e| format!("cannot read transaction image {name}: {e}"))
        };
        Ok(Self {
            core: read(target.core)?,
            companion: companion.then(|| read(target.companion)).transpose()?,
            marker: FileSeal::read(root, MANIFEST, MAX_METADATA)
                .map_err(|e| format!("cannot read transaction image {MANIFEST}: {e}"))?,
        })
    }
}

impl ImagePlan {
    pub(super) fn capture(
        work: &Path,
        target: Target,
        before_companion: Option<bool>,
        after_companion: bool,
    ) -> Result<Self, String> {
        Ok(Self {
            before: before_companion
                .map(|companion| Inventory::read(&work.join("before"), target, companion))
                .transpose()?,
            after: Inventory::read(&work.join("after"), target, after_companion)?,
        })
    }

    pub(super) fn has_before(&self) -> bool {
        self.before.is_some()
    }

    /// Companion membership of the before image (`None` when the
    /// transaction has no before image at all).
    pub(super) fn before_companion(&self) -> Option<bool> {
        self.before.as_ref().map(|before| before.companion.is_some())
    }

    /// Companion membership of the after image.
    pub(super) fn after_companion(&self) -> bool {
        self.after.companion.is_some()
    }

    /// Whether the two images hold identical binaries — same core
    /// seal, same companion seal or absence. The marker may still
    /// differ (an editor-only change rewrites it), so this is the
    /// binary-identity test finalization classifies by.
    pub(super) fn same_binaries(&self) -> bool {
        self.before.as_ref().is_some_and(|before| {
            before.core == self.after.core && before.companion == self.after.companion
        })
    }

    /// Whether the two images carry the identical marker manifest.
    pub(super) fn same_marker(&self) -> bool {
        self.before
            .as_ref()
            .is_some_and(|before| before.marker == self.after.marker)
    }

    pub(super) fn matches_before(&self, root: &Path, target: Target) -> Result<bool, String> {
        if let Some(before) = &self.before {
            return Ok(&Inventory::read(root, target, before.companion.is_some())? == before);
        }
        // A first install claims only its own set's files: a
        // non-member file that happens to share a name is not ours
        // and neither blocks nor enters the transaction.
        let mut names = vec![target.core, MANIFEST];
        if self.after.companion.is_some() {
            names.push(target.companion);
        }
        for name in names {
            match fs::symlink_metadata(root.join(name)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Ok(_) => return Ok(false),
                Err(e) => return Err(format!("cannot inspect first-install destination: {e}")),
            }
        }
        Ok(true)
    }

    /// The retained journal's after image is the identity record of
    /// the state the last completed transaction produced. Name the
    /// first live managed file that differs from it, if any. A
    /// record whose component set differs from the caller's set
    /// makes no claim — it predates a membership change — and
    /// reports no mismatch.
    pub(super) fn record_mismatch(
        &self,
        root: &Path,
        target: Target,
        companion: bool,
    ) -> Result<Option<&'static str>, String> {
        if self.after.companion.is_some() != companion {
            return Ok(None);
        }
        let live = Inventory::read(root, target, companion)?;
        if live.core != self.after.core {
            return Ok(Some(target.core));
        }
        if live.companion != self.after.companion {
            return Ok(Some(target.companion));
        }
        if live.marker != self.after.marker {
            return Ok(Some(MANIFEST));
        }
        Ok(None)
    }

    pub(super) fn read_marker(
        &self,
        image: &Path,
        target: Target,
        journal: &Journal,
        restore: bool,
    ) -> Result<Option<Vec<u8>>, String> {
        let (expected, version) = if restore {
            (self.before.as_ref(), journal.before_version.as_deref())
        } else {
            (Some(&self.after), Some(journal.after_version.as_str()))
        };
        let Some(expected) = expected else {
            checked_metadata(image, true)
                .map_err(|e| format!("cannot verify absent prior image: {e}"))?;
            if fs::read_dir(image)
                .map_err(|e| e.to_string())?
                .next()
                .is_some()
            {
                return Err("unexpected files in the absent prior snapshot".into());
            }
            return Ok(None);
        };
        let mut file = open_managed_file(image, MANIFEST)
            .map_err(|e| format!("cannot open snapshotted install marker: {e}"))?;
        let bytes = read_limited(&mut file, MAX_METADATA, MANIFEST)?;
        let marker: InstallManifest = parse_toml(&bytes, MANIFEST)?;
        if FileSeal::of_bytes(&bytes) != expected.marker
            || Some(marker.version.as_str()) != version
            || marker.target != target.triple
            || marker.channel != journal.channel
            || marker.config_root.canonicalize().ok() != journal.config_root.canonicalize().ok()
            || !marker.set_is_valid(target)
        {
            return Err("snapshotted install marker disagrees with the journal".into());
        }
        // The marker's own component set decides which binaries its
        // inventory must hold; the two must agree exactly.
        if Inventory::read(image, target, marker.has_companion(target))? != *expected {
            return Err("transaction image snapshots changed".into());
        }
        Ok(Some(bytes))
    }

    pub(super) fn verify_backup_copies(&self, after: &Self) -> Result<(), String> {
        if self.before.as_ref().is_some_and(|before| {
            before.core == after.after.core && before.companion == after.after.companion
        }) {
            Ok(())
        } else {
            Err("replacement binaries disagree with the retained snapshot".into())
        }
    }
}

pub(super) fn recover_images(
    install: &InstallLock,
    journal: &Journal,
    registry: Option<&Path>,
    boundary: impl Fn(&str),
) -> Result<Journal, String> {
    if journal.registry_change != registry.is_some() {
        return Err("registry lock does not match the transaction plan".into());
    }
    let plan = journal
        .images
        .as_ref()
        .ok_or("missing journal image plan")?;
    let target = Target::for_installation()?;
    let work = super::retained::workspace(&install.root, journal);
    checked_metadata(&work, true).map_err(|e| format!("private transaction workspace: {e}"))?;
    let mut current = journal.clone();
    let result = if current.phase == Phase::Applying {
        plan.read_marker(&work.join("before"), target, &current, true)?;
        if let Some((editor, registry)) = current.editor.as_ref().zip(registry) {
            editor.verify(registry, &current.id, target, true)?;
        }
        let result = reconcile(
            install,
            &current,
            &work.join("after"),
            target,
            plan,
            registry,
            &boundary,
        );
        if result.is_err() {
            let mut restoring = current.clone();
            restoring.phase = Phase::Restoring;
            install.save(Some(&current), &restoring)?;
            current = restoring;
            boundary("restoring");
        }
        result
    } else {
        Ok(())
    };
    if current.phase == Phase::Restoring {
        reconcile(
            install,
            &current,
            &work.join("before"),
            target,
            plan,
            registry,
            &boundary,
        )
        .map_err(|rollback| match result {
            Err(apply) => {
                format!("update failed ({apply}); recovery is still required ({rollback})")
            }
            Ok(()) => rollback,
        })?;
    }
    let mut terminal = current.clone();
    terminal.phase = if current.phase == Phase::Restoring {
        Phase::Restored
    } else {
        Phase::Committed
    };
    install.save(Some(&current), &terminal)?;
    boundary("terminal");
    Ok(terminal)
}

fn reconcile(
    install: &InstallLock,
    journal: &Journal,
    image: &Path,
    target: Target,
    plan: &ImagePlan,
    registry: Option<&Path>,
    boundary: &impl Fn(&str),
) -> Result<(), String> {
    let restore = journal.phase == Phase::Restoring;
    let marker = plan.read_marker(image, target, journal, restore)?;
    let editor = journal.editor.as_ref().zip(registry);
    if let Some((editor, registry)) = editor {
        editor.verify(registry, &journal.id, target, restore)?;
    }
    let (desired, alternative) = if restore {
        (plan.before.as_ref(), Some(&plan.after))
    } else {
        (Some(&plan.after), plan.before.as_ref())
    };
    let wanted_marker = desired.map(|files| &files.marker);
    let prior_marker = alternative.map(|files| &files.marker);
    let live_marker = active_seal(FileSeal::read(&install.root, MANIFEST, MAX_METADATA), MANIFEST)?;
    if live_marker.as_ref() != wanted_marker && live_marker.as_ref() != prior_marker {
        return Err("managed install marker changed outside the journal".into());
    }
    for (name, wanted, other) in [
        (
            target.core,
            desired.map(|files| &files.core),
            alternative.map(|files| &files.core),
        ),
        (
            target.companion,
            desired.and_then(|files| files.companion.as_ref()),
            alternative.and_then(|files| files.companion.as_ref()),
        ),
    ] {
        // A component in neither image is not this transaction's to
        // touch: a same-named file in the bin directory is externally
        // managed and stays exactly as it is.
        if wanted.is_none() && other.is_none() {
            continue;
        }
        replace_image(&install.root, image, journal, name, wanted, other, boundary)?;
    }
    if let Some((editor, registry)) = editor {
        editor.reconcile(registry, journal, target, boundary)?;
    }
    // Compare inside the existing atomic persistence operation. There is no
    // gap with an absent managed marker while either executable is in flight.
    if marker.is_none() {
        if live_marker.is_some() {
            fs::remove_file(install.root.join(MANIFEST))
                .and_then(|()| crate::extensions::sync_managed_directory(&install.root))
                .map_err(|e| format!("cannot withdraw first-install marker: {e}"))?;
        }
    } else {
        transact_bytes(
            &install.root.join(MANIFEST),
            &TransactOpts::default(),
            |current| {
                let found = current.map(FileSeal::of_bytes);
                if found.as_ref() == wanted_marker {
                    return Ok(None);
                }
                if found.as_ref() != prior_marker {
                    return Err("managed install marker changed outside the journal");
                }
                Ok(marker)
            },
        )
        .map_err(|e| format!("cannot publish managed install marker: {e}"))?;
    }
    boundary("marker");
    Ok(())
}

fn active_seal(read: io::Result<FileSeal>, name: &str) -> Result<Option<FileSeal>, String> {
    match read {
        Ok(seal) => Ok(Some(seal)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot inspect transaction image {name}: {e}")),
    }
}

fn replace_image(
    root: &Path,
    source: &Path,
    journal: &Journal,
    name: &str,
    desired: Option<&FileSeal>,
    alternative: Option<&FileSeal>,
    boundary: &impl Fn(&str),
) -> Result<(), String> {
    let row = |name: &str| active_seal(FileSeal::read_executable(root, name), name);
    let current = row(name)?;
    if current.as_ref() == desired {
        return Ok(());
    }
    if current.is_some() && current.as_ref() != alternative {
        return Err(format!(
            "live image {name} disagrees with the update journal"
        ));
    }
    let retired_name = |direction| format!(".gev-retired-{}-{direction}-{name}", journal.id);
    let forward = retired_name("apply");
    let reverse = retired_name("restore");
    if current.is_none()
        && alternative.is_some()
        && ![row(&forward)?, row(&reverse)?].iter().any(|seal| {
            seal.as_ref()
                .is_some_and(|seal| Some(seal) == desired || Some(seal) == alternative)
        })
    {
        return Err(format!(
            "live image {name} is missing without a recorded displacement"
        ));
    }
    let pending = desired
        .map(|desired| stage_image(root, source, name, desired))
        .transpose()?;
    let live = root.join(name);
    if current.is_some() {
        let retired = if journal.phase == Phase::Restoring {
            reverse
        } else {
            forward
        };
        publish_managed(&live, &root.join(retired))
            .map_err(|e| format!("cannot move active {name} aside: {e}"))?;
        boundary(&format!("{name}-moved"));
    }
    if let Some(scratch) = pending {
        publish_managed(&scratch.path().join(name), &live)
            .map_err(|e| format!("cannot publish {name}: {e}"))?;
        boundary(&format!("{name}-published"));
    }
    Ok(())
}

fn stage_image(
    root: &Path,
    source: &Path,
    name: &str,
    desired: &FileSeal,
) -> Result<Staging, String> {
    let scratch = Staging::new(root, "publish-image")
        .map_err(|e| format!("cannot stage replacement image: {e}"))?;
    let staged = scratch.path().join(name);
    let input = open_managed_file(source, name)
        .map_err(|e| format!("cannot open snapshotted {name}: {e}"))?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)
        .map_err(|e| format!("cannot create replacement image: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = input
            .metadata()
            .map_err(|e| e.to_string())?
            .permissions()
            .mode()
            & 0o777;
        output
            .set_permissions(std::fs::Permissions::from_mode(mode))
            .map_err(|e| format!("cannot preserve replacement mode: {e}"))?;
    }
    io::copy(&mut input.take(MAX_EXECUTABLE + 1), &mut output)
        .map_err(|e| format!("cannot copy replacement image: {e}"))?;
    output
        .flush()
        .and_then(|()| output.sync_all())
        .map_err(|e| format!("cannot sync replacement image: {e}"))?;
    drop(output);
    if FileSeal::read_executable(scratch.path(), name).map_err(|e| e.to_string())? != *desired
    {
        return Err(format!("replacement image {name} changed during staging"));
    }
    Ok(scratch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::{registry_path, update_registry_lock, RegistryClaim};
    use crate::update::transaction::{editor, reconcile_locked, recover_at, retained, Channel, JOURNAL};
    use std::fs;
    use std::path::PathBuf;
    use std::process::{Child, Command};
    use std::thread;
    use std::time::{Duration, Instant};

    const ROOT_ENV: &str = "GEV_TEST_IMAGE_TX_ROOT";
    const CUT_ENV: &str = "GEV_TEST_IMAGE_TX_CUT";

    struct ChildGuard(Child);

    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn image_transaction_child() {
        let Some(root) = std::env::var_os(ROOT_ENV) else {
            return;
        };
        let root = PathBuf::from(root);
        let cut = std::env::var(CUT_ENV).unwrap();
        let lock = InstallLock::acquire(&root).unwrap();
        let journal = lock.load().unwrap().unwrap();
        let stop = |point: &str| {
            if point == cut {
                fs::write(root.join("ready"), point).unwrap();
                thread::sleep(Duration::from_secs(30));
                panic!("parent did not terminate image transaction");
            }
        };
        let registry = journal.registry_change.then(|| {
            let path = registry_path(&journal.config_root, false).unwrap();
            let guard = update_registry_lock(
                &path,
                RegistryClaim {
                    id: journal.id.clone(),
                    install_root: lock.root.clone(),
                },
            )
            .unwrap();
            guard
        });
        if journal.production {
            reconcile_locked(&lock, &journal, registry.as_ref(), stop).unwrap();
            return;
        }
        stop("applying");
        recover_images(
            &lock,
            &journal,
            registry.as_ref().map(|lock| lock.path()),
            stop,
        )
        .unwrap();
    }

    struct Fixture {
        home: Staging,
        root: PathBuf,
        work: PathBuf,
        target: Target,
        registry: Option<PathBuf>,
        subset: bool,
    }

    impl Fixture {
        fn new() -> Self {
            Self::make(None, false)
        }

        fn with_registry(inherit: Option<bool>) -> Self {
            Self::make(Some(inherit), false)
        }

        /// A core-only installation: no companion anywhere, no
        /// editor in the manifest set (A9.3b subset fixture).
        fn core_only() -> Self {
            Self::make_with(None, false, (true, true), false, None)
        }

        /// A production membership change: the before image is the
        /// full set, the after image is core-only (A9.3b amendment).
        /// A registry exists (production journals require one) but
        /// no editor registration is staged.
        fn membership() -> Self {
            Self::make_with(Some(None), true, (false, true), true, None)
        }

        /// The same membership change with no generation retained
        /// before it: finalization has nothing to invalidate, and
        /// must still never retain the membership journal itself.
        fn membership_no_prior() -> Self {
            Self::make_with(Some(None), true, (false, true), false, None)
        }

        /// A production editor-only change: identical versions and
        /// binary images on both sides; only the editor overlay
        /// changes (`add` registers the managed editor, otherwise
        /// the transaction unregisters it). The core rollback
        /// target — the generation retained before it — must
        /// survive untouched (Hana's B3).
        fn editor_only(add: bool) -> Self {
            Self::make_with(Some(Some(false)), true, (false, false), true, Some(add))
        }

        fn make(registration: Option<Option<bool>>, production: bool) -> Self {
            Self::make_with(registration, production, (false, false), production, None)
        }

        fn make_with(
            registration: Option<Option<bool>>,
            production: bool,
            subsets: (bool, bool),
            with_previous: bool,
            editor_only: Option<bool>,
        ) -> Self {
            let (subset_before, subset_after) = subsets;
            let subset = subset_before;
            // Unique operation name per instance: parallel tests
            // share the process id in Staging names and can share
            // the nonce's clock tick (see the editor fixture).
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let operation = format!(
                "image-crash-{}",
                SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            );
            let temp = std::env::temp_dir().canonicalize().unwrap();
            let home = Staging::new(&temp, &operation).unwrap();
            let root = home.path().join("install");
            let config = home.path().join(".config/gev");
            let id = "fa".repeat(16);
            let work = if production {
                root.join(format!("backup/1.0.0-{id}"))
            } else {
                root.join(format!(".gev-transaction-{id}"))
            };
            let target = Target::for_installation().unwrap();
            fs::create_dir_all(&config).unwrap();
            for (side, version, side_subset) in [
                ("before", "1.0.0", subset_before),
                ("after", "1.1.0", subset_after),
            ] {
                // An editor-only change keeps one version and one
                // set of binary images on both sides.
                let version = if editor_only.is_some() { "1.0.0" } else { version };
                let image = work.join(side);
                fs::create_dir_all(&image).unwrap();
                fs::write(image.join(target.core), format!("{version} core")).unwrap();
                if !side_subset {
                    fs::write(image.join(target.companion), format!("{version} rrg")).unwrap();
                }
                let mut files = vec![target.core.to_string()];
                if !side_subset {
                    files.push(target.companion.into());
                }
                let editor_package = match editor_only {
                    Some(true) if side == "before" => String::new(),
                    Some(false) if side == "after" => String::new(),
                    Some(_) => "gev-editor".into(),
                    None if side_subset => String::new(),
                    None => "gev-editor".into(),
                };
                let manifest = InstallManifest {
                    channel: Channel::Stable,
                    version: version.into(),
                    target: target.triple.into(),
                    config_root: config.clone(),
                    files,
                    editor_package,
                };
                fs::write(image.join(MANIFEST), toml::to_string(&manifest).unwrap()).unwrap();
            }
            let mut names = vec![target.core, MANIFEST];
            if !subset_before {
                names.insert(1, target.companion);
            }
            for name in names {
                fs::copy(work.join("before").join(name), root.join(name)).unwrap();
            }
            let registry = registration.map(|_| registry_path(&config, true).unwrap());
            let mut editor = None;
            if let Some(registry) = &registry {
                fs::create_dir(registry.join("third-party")).unwrap();
                fs::write(
                    registry.join("third-party/keep"),
                    "third-party registration",
                )
                .unwrap();
                fs::create_dir_all(config.join("extension-data/gev-editor")).unwrap();
                fs::write(config.join("extension-data/gev-editor/keep"), "editor data").unwrap();
                fs::write(config.join("ai.toml"), "configuration").unwrap();
                fs::write(config.join("gevcard.toml"), "credentials").unwrap();
                if let Some(add) = editor_only {
                    // Stage exactly one side of the editor overlay:
                    // an addition has only the after registration
                    // (nothing is live), a removal only the before
                    // registration (which is also the live one).
                    let staged = editor::workspace(registry, &id);
                    let write_registration = |path: PathBuf, text: &str| {
                        fs::create_dir_all(path.join("package")).unwrap();
                        fs::write(
                            path.join("package/extension.toml"),
                            format!("{text} manifest"),
                        )
                        .unwrap();
                        fs::write(path.join("package").join(target.editor), text).unwrap();
                        fs::write(path.join(".inherit-environment"), b"inherit\n").unwrap();
                    };
                    if add {
                        write_registration(staged.join("after"), "new editor");
                    } else {
                        write_registration(staged.join("before"), "old editor");
                        write_registration(registry.join("gev-editor"), "old editor");
                    }
                    editor = Some(editor::EditorPlan::capture(registry, &id, target).unwrap());
                } else if let Some(inherit) = registration.flatten() {
                    let staged = editor::workspace(registry, &id);
                    for (path, text) in [
                        (staged.join("before"), "old editor"),
                        (staged.join("after"), "new editor"),
                        (registry.join("gev-editor"), "old editor"),
                    ] {
                        fs::create_dir_all(path.join("package")).unwrap();
                        fs::write(
                            path.join("package/extension.toml"),
                            format!("{text} manifest"),
                        )
                        .unwrap();
                        fs::write(path.join("package").join(target.editor), text).unwrap();
                        if inherit {
                            fs::write(path.join(".inherit-environment"), b"inherit\r\n").unwrap();
                        }
                    }
                    editor = Some(editor::EditorPlan::capture(registry, &id, target).unwrap());
                }
            }
            let mut journal = Journal {
                schema: 1,
                id,
                phase: Phase::Prepared,
                channel: Channel::Stable,
                target: target.triple.into(),
                config_root: config,
                before_version: Some("1.0.0".into()),
                after_version: if editor_only.is_some() {
                    "1.0.0".into()
                } else {
                    "1.1.0".into()
                },
                registry_change: registry.is_some(),
                production,
                previous: None,
                images: Some(ImagePlan {
                    before: Some(
                        Inventory::read(&work.join("before"), target, !subset_before).unwrap(),
                    ),
                    after: Inventory::read(&work.join("after"), target, !subset_after).unwrap(),
                }),
                editor,
            };
            let lock = InstallLock::acquire(&root).unwrap();
            if production && with_previous {
                let mut previous = journal.clone();
                previous.id = "ed".repeat(16);
                previous.before_version = Some("0.9.0".into());
                previous.after_version = "1.0.0".into();
                previous.editor = None;
                previous.phase = Phase::Committed;
                // A genuine retained generation, not a bare index
                // entry: real before/after snapshots in its own
                // workspace and an image plan captured from them.
                // Its after image is the state the main transaction
                // starts from — the main journal's before image.
                let prior_work = retained::workspace(&root, &previous);
                for side in ["before", "after"] {
                    fs::create_dir_all(prior_work.join(side)).unwrap();
                }
                for name in [target.core, target.companion, MANIFEST] {
                    let source = work.join("before").join(name);
                    if source.is_file() {
                        fs::copy(&source, prior_work.join("after").join(name)).unwrap();
                    }
                }
                fs::write(prior_work.join("before").join(target.core), "0.9.0 core\n")
                    .unwrap();
                if prior_work.join("after").join(target.companion).is_file() {
                    fs::write(
                        prior_work.join("before").join(target.companion),
                        "0.9.0 rrg\n",
                    )
                    .unwrap();
                }
                let after_marker =
                    fs::read_to_string(prior_work.join("after").join(MANIFEST)).unwrap();
                let before_marker =
                    after_marker.replacen("version = \"1.0.0\"", "version = \"0.9.0\"", 1);
                assert!(
                    before_marker.contains("version = \"0.9.0\""),
                    "prior before-marker must declare 0.9.0"
                );
                fs::write(prior_work.join("before").join(MANIFEST), &before_marker).unwrap();
                previous.images = Some(
                    ImagePlan::capture(
                        &prior_work,
                        target,
                        Some(!subset_before),
                        !subset_before,
                    )
                    .unwrap(),
                );
                retained::finalize(&lock, &previous, registry.as_deref(), &|_| {}).unwrap();
                journal.previous = retained::reference(&previous);
            }
            lock.save(None, &journal).unwrap();
            if let Some(registry) = registry.as_ref().filter(|_| !production) {
                let owner = RegistryClaim {
                    id: journal.id.clone(),
                    install_root: lock.root.clone(),
                };
                update_registry_lock(registry, owner)
                    .unwrap()
                    .claim()
                    .unwrap();
            }
            if !production {
                let prepared = journal.clone();
                journal.phase = Phase::Applying;
                lock.save(Some(&prepared), &journal).unwrap();
            }
            Self {
                home,
                root,
                work,
                target,
                registry,
                subset,
            }
        }

        fn kill_at(&self, point: &str) {
            let ready = self.root.join("ready");
            match fs::remove_file(&ready) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => panic!("cannot reset interruption fixture: {e}"),
            }
            let mut child = ChildGuard(
                Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "update::transaction::images::tests::image_transaction_child",
                    ])
                    .env(ROOT_ENV, &self.root)
                    .env(CUT_ENV, point)
                    .spawn()
                    .unwrap(),
            );
            let deadline = Instant::now() + Duration::from_secs(12);
            while !ready.is_file() {
                assert!(
                    child.0.try_wait().unwrap().is_none(),
                    "transaction exited before {point}"
                );
                assert!(
                    Instant::now() < deadline,
                    "transaction did not reach {point}"
                );
                thread::sleep(Duration::from_millis(10));
            }
            child.0.kill().unwrap();
            child.0.wait().unwrap();
            assert_eq!(self.root.join(JOURNAL).exists(), point != "journal-removed");
        }

        fn assert_recovery(&self, outcome: &str) {
            assert!(recover_at(&self.root, self.home.path()).unwrap());
            assert!(!recover_at(&self.root, self.home.path()).unwrap());
            assert_eq!(
                Inventory::read(&self.root, self.target, !self.subset).unwrap(),
                Inventory::read(&self.work.join(outcome), self.target, !self.subset).unwrap()
            );
            assert!(!self.root.join(JOURNAL).exists());
            if let Some(registry) = &self.registry {
                assert!(!registry.join(".gev-managed-update").exists());
                assert_eq!(
                    fs::read(registry.join("third-party/keep")).unwrap(),
                    b"third-party registration"
                );
                let config = registry.parent().unwrap();
                assert_eq!(
                    fs::read(config.join("extension-data/gev-editor/keep")).unwrap(),
                    b"editor data"
                );
                assert_eq!(fs::read(config.join("ai.toml")).unwrap(), b"configuration");
                assert_eq!(
                    fs::read(config.join("gevcard.toml")).unwrap(),
                    b"credentials"
                );
            }
        }
    }

    #[test]
    fn interrupted_retention_and_cleanup_resume() {
        for point in ["claim-published", "applying", "backup-index", "backup-pruned",
            "retired-marker", "retired-cleanup", "claim-released", "journal-removed"] {
            let fixture = Fixture::make(Some(Some(false)), true);
            let expected = Inventory::read(&fixture.work.join("after"), fixture.target, true).unwrap();
            fixture.kill_at(point);
            assert_eq!(recover_at(&fixture.root, fixture.home.path()).unwrap(), point != "journal-removed");
            assert!(!recover_at(&fixture.root, fixture.home.path()).unwrap());
            assert_eq!(Inventory::read(&fixture.root, fixture.target, true).unwrap(), expected);
            let index = retained::load(&fixture.root).unwrap().unwrap();
            assert_eq!(index.before_version.as_deref(), Some("1.0.0"));
            assert_eq!(index.after_version, "1.1.0");
            assert!(!fixture.work.join("after").exists());
            assert!(fixture.work.join("before").is_dir());
            assert!(!fixture.registry.unwrap().join(".gev-managed-update").exists());
            assert!(!fixture.root.join("backup").join(format!("0.9.0-{}", "ed".repeat(16))).exists());
        }
    }

    #[test]
    fn membership_change_invalidates_the_retained_generation() {
        // Hana's membership policy, executed end to end: the
        // transaction lands the core-only after state, but neither
        // the generation retained before it nor the membership
        // transaction itself survives as a rollback target.
        let fixture = Fixture::membership();
        assert!(recover_at(&fixture.root, fixture.home.path()).unwrap());
        assert!(!recover_at(&fixture.root, fixture.home.path()).unwrap());
        // Landed: the after image's core and manifest, no companion.
        assert_eq!(
            fs::read(fixture.root.join(fixture.target.core)).unwrap(),
            b"1.1.0 core"
        );
        assert!(!fixture.root.join(fixture.target.companion).exists());
        let marker: InstallManifest = crate::update::parse_toml(
            &fs::read(fixture.root.join(MANIFEST)).unwrap(),
            MANIFEST,
        )
        .unwrap();
        assert_eq!(marker.files, [fixture.target.core.to_string()]);
        assert!(marker.editor_package.is_empty());
        // Invalidated: no retained index, and the membership
        // workspace (including its before image) is pruned, while
        // the pre-change generation's workspace is pruned by the
        // ordinary previous-generation rule.
        assert!(retained::load(&fixture.root).unwrap().is_none());
        assert!(!fixture.work.exists());
        assert!(
            !fixture
                .root
                .join("backup")
                .join(format!("0.9.0-{}", "ed".repeat(16)))
                .exists()
        );
    }

    fn assert_membership_landed(fixture: &Fixture) {
        assert_eq!(
            fs::read(fixture.root.join(fixture.target.core)).unwrap(),
            b"1.1.0 core"
        );
        assert!(!fixture.root.join(fixture.target.companion).exists());
        let marker: InstallManifest = crate::update::parse_toml(
            &fs::read(fixture.root.join(MANIFEST)).unwrap(),
            MANIFEST,
        )
        .unwrap();
        assert_eq!(marker.files, [fixture.target.core.to_string()]);
        // No dangling retained index, no pending journal, and the
        // membership workspace is fully pruned.
        assert!(retained::load(&fixture.root).unwrap().is_none());
        assert!(!fixture.root.join(JOURNAL).exists());
        assert!(!fixture.work.exists());
    }

    #[test]
    fn interrupted_membership_finalization_recovers_at_every_boundary() {
        // Hana's B1: finalization of a membership change must be
        // safely re-entrant at every boundary, with and without a
        // generation retained before it. Classification comes from
        // the journal, so pruning the workspace cannot lose it.
        for with_prior in [true, false] {
            let mut points = vec!["backup-index", "retired-marker", "retired-cleanup"];
            if with_prior {
                points.push("backup-pruned");
            }
            for point in points {
                let fixture = if with_prior {
                    Fixture::membership()
                } else {
                    Fixture::membership_no_prior()
                };
                // Prerequisite, asserted before the interruption
                // is triggered: the prior case starts from a
                // genuine retained generation — an index whose
                // journal carries an image plan matching real
                // snapshots in its own workspace — and the
                // no-prior case starts with no retained state.
                match retained::load(&fixture.root).unwrap() {
                    Some(prior) if with_prior => {
                        assert_eq!(prior.before_version.as_deref(), Some("0.9.0"));
                        let plan = prior
                            .images
                            .as_ref()
                            .expect("the prior generation carries its image plan");
                        assert!(plan.before.is_some());
                        let prior_work = retained::workspace(&fixture.root, &prior);
                        assert!(
                            prior_work.join("before").join(fixture.target.core).is_file(),
                            "the prior generation's before snapshot must exist"
                        );
                        assert!(
                            prior_work
                                .join("before")
                                .join(fixture.target.companion)
                                .is_file()
                        );
                    }
                    None if !with_prior => {}
                    _ => panic!("unexpected retained state before the kill"),
                }
                fixture.kill_at(point);
                assert!(
                    recover_at(&fixture.root, fixture.home.path()).unwrap(),
                    "recovery after kill at {point} (prior: {with_prior})"
                );
                assert!(!recover_at(&fixture.root, fixture.home.path()).unwrap());
                assert_membership_landed(&fixture);
            }
        }
    }

    #[test]
    fn repeated_membership_recovery_interruptions_still_land() {
        // Kill the first recovery inside finalization too: the
        // second recovery must classify the change exactly as the
        // first did and finish the invalidation.
        let fixture = Fixture::membership();
        let prior = retained::load(&fixture.root)
            .unwrap()
            .expect("the repeated-interruption fixture retains a prior generation");
        assert!(
            retained::workspace(&fixture.root, &prior)
                .join("before")
                .join(fixture.target.core)
                .is_file(),
            "the prior generation's before snapshot must exist before the kill"
        );
        fixture.kill_at("backup-index");
        fixture.kill_at("retired-cleanup");
        assert!(recover_at(&fixture.root, fixture.home.path()).unwrap());
        assert!(!recover_at(&fixture.root, fixture.home.path()).unwrap());
        assert_membership_landed(&fixture);
        assert!(
            !fixture
                .root
                .join("backup")
                .join(format!("0.9.0-{}", "ed".repeat(16)))
                .exists()
        );
    }

    #[test]
    fn editor_only_change_preserves_the_core_rollback_target() {
        // Hana's B3: the editor is an overlay on the binary set.
        // Adding or removing it — same version, identical binary
        // images — must leave the retained core generation exactly
        // where it was, while the registration follows the change.
        for add in [true, false] {
            let fixture = Fixture::editor_only(add);
            assert!(recover_at(&fixture.root, fixture.home.path()).unwrap());
            assert!(!recover_at(&fixture.root, fixture.home.path()).unwrap());
            let index = retained::load(&fixture.root)
                .unwrap()
                .expect("editor-only change must preserve the retained generation");
            assert_eq!(index.id, "ed".repeat(16), "add: {add}");
            assert_eq!(index.after_version, "1.0.0");
            assert!(
                fixture
                    .root
                    .join("backup")
                    .join(format!("0.9.0-{}", "ed".repeat(16)))
                    .is_dir(),
                "the retained generation's workspace survives (add: {add})"
            );
            let registry = fixture.registry.as_ref().unwrap();
            assert_eq!(
                registry.join("gev-editor").exists(),
                add,
                "registration follows the editor-only change (add: {add})"
            );
            if add {
                assert_eq!(
                    fs::read(
                        registry
                            .join("gev-editor/package")
                            .join(fixture.target.editor)
                    )
                    .unwrap(),
                    b"new editor"
                );
            }
            let marker: InstallManifest = crate::update::parse_toml(
                &fs::read(fixture.root.join(MANIFEST)).unwrap(),
                MANIFEST,
            )
            .unwrap();
            assert_eq!(marker.editor_package.is_empty(), !add);
            assert!(!fixture.root.join(JOURNAL).exists());
        }
    }

    #[test]
    fn retained_record_names_a_replaced_managed_binary() {
        // The retained record is the after image of the last
        // completed transaction. A live binary that differs from
        // it is named; the record makes no claim for a caller
        // whose component set differs from the record's.
        let fixture = Fixture::new();
        let plan = ImagePlan::capture(fixture.work.as_path(), fixture.target, Some(true), true)
            .unwrap();
        // The root still holds the before state: the core differs.
        assert_eq!(
            plan.record_mismatch(&fixture.root, fixture.target, true)
                .unwrap(),
            Some(fixture.target.core)
        );
        // Land the after state by hand: no mismatch.
        for name in [fixture.target.core, fixture.target.companion, MANIFEST] {
            fs::copy(fixture.work.join("after").join(name), fixture.root.join(name)).unwrap();
        }
        assert_eq!(
            plan.record_mismatch(&fixture.root, fixture.target, true)
                .unwrap(),
            None
        );
        // Replace the companion outside any transaction: it is named.
        fs::write(
            fixture.root.join(fixture.target.companion),
            b"user replacement",
        )
        .unwrap();
        assert_eq!(
            plan.record_mismatch(&fixture.root, fixture.target, true)
                .unwrap(),
            Some(fixture.target.companion)
        );
        // A core-only caller is outside this record's set: no claim.
        assert_eq!(
            plan.record_mismatch(&fixture.root, fixture.target, false)
                .unwrap(),
            None
        );
    }

    #[test]
    fn interrupted_core_only_transaction_resumes_after_each_boundary() {
        // The A9.3b subset case of the kill-point matrix: no
        // companion exists in either image, and recovery must land
        // the core (or restore it) without ever inventing one.
        let target = Target::for_installation().unwrap();
        for point in [
            "applying".to_owned(),
            format!("{}-moved", target.core),
            format!("{}-published", target.core),
            "marker".into(),
            "terminal".into(),
        ] {
            let fixture = Fixture::core_only();
            fixture.kill_at(&point);
            fixture.assert_recovery("after");
            assert!(!fixture.root.join(target.companion).exists());
        }
    }

    #[test]
    fn interrupted_image_transaction_resumes_after_each_publication_boundary() {
        let target = Target::for_installation().unwrap();
        for point in [
            "applying".to_owned(),
            format!("{}-moved", target.core),
            format!("{}-published", target.core),
            format!("{}-moved", target.companion),
            format!("{}-published", target.companion),
            "marker".into(),
            "terminal".into(),
        ] {
            let fixture = Fixture::new();
            fixture.kill_at(&point);
            fixture.assert_recovery("after");
        }
    }

    #[test]
    fn committed_transaction_removes_the_redundant_displaced_editor() {
        let fixture = Fixture::make(Some(Some(true)), true);
        assert!(recover_at(&fixture.root, fixture.home.path()).unwrap());
        assert!(!recover_at(&fixture.root, fixture.home.path()).unwrap());
        let registry = fixture.registry.as_ref().unwrap();
        let work = editor::workspace(registry, &"fa".repeat(16));
        // The live editor is the new registration.
        assert_eq!(
            fs::read(registry.join("gev-editor/package").join(fixture.target.editor)).unwrap(),
            b"new editor"
        );
        // The retained previous generation survives as the rollback source,
        // verified through the published index exactly as rollback reads it.
        let index = retained::load(&fixture.root).unwrap().unwrap();
        let backup = index
            .editor
            .as_ref()
            .unwrap()
            .backup_package(registry, &index.id, fixture.target)
            .unwrap()
            .unwrap();
        assert_eq!(
            fs::read(backup.join(fixture.target.editor)).unwrap(),
            b"old editor"
        );
        // But the displaced duplicate and the spent after snapshot are gone:
        // steady state holds two editor copies, not three.
        assert!(!work.join("retired-apply").exists());
        assert!(!work.join("after").exists());
        assert!(work.join("before").is_dir());
    }

    #[test]
    fn killed_transaction_staging_is_swept_by_recovery() {
        // Hana's A9.4 D3 forced-termination case: the worker is killed
        // after displacing the live core, leaving its publish staging —
        // a full core copy — in the install root.
        let fixture = Fixture::new();
        fixture.kill_at(&format!("{}-moved", fixture.target.core));
        let staging = |root: &PathBuf| {
            fs::read_dir(root)
                .unwrap()
                .filter_map(|entry| entry.ok())
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| name.starts_with(".publish-image-"))
                })
                .map(|entry| entry.path())
                .collect::<Vec<_>>()
        };
        let orphans = staging(&fixture.root);
        assert_eq!(orphans.len(), 1, "kill left no publish staging behind");
        assert!(orphans[0].join(fixture.target.core).is_file());
        fixture.assert_recovery("after");
        assert!(staging(&fixture.root).is_empty());
    }

    #[test]
    fn invalid_forward_snapshot_restores_after_a_partial_native_move() {
        let fixture = Fixture::new();
        fixture.kill_at(&format!("{}-moved", fixture.target.core));
        fs::write(
            fixture.work.join("after").join(fixture.target.companion),
            "changed",
        )
        .unwrap();
        fixture.assert_recovery("before");
    }

    #[cfg(unix)]
    #[test]
    fn changed_executable_permissions_restore_the_prior_snapshot() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = Fixture::new();
        fixture.kill_at(&format!("{}-moved", fixture.target.core));
        let staged = fixture.work.join("after").join(fixture.target.core);
        fs::set_permissions(staged, fs::Permissions::from_mode(0o777)).unwrap();
        fixture.assert_recovery("before");
    }

    #[test]
    fn invalid_prior_snapshot_blocks_writes_before_recovery() {
        let fixture = Fixture::new();
        let active = Inventory::read(&fixture.root, fixture.target, true).unwrap();
        fs::write(
            fixture.work.join("before").join(fixture.target.core),
            "changed",
        )
        .unwrap();
        assert!(recover_at(&fixture.root, fixture.home.path())
            .unwrap_err()
            .contains("snapshots changed"));
        assert_eq!(
            Inventory::read(&fixture.root, fixture.target, true).unwrap(),
            active
        );
        assert!(fixture.root.join(JOURNAL).exists());
    }

    #[test]
    fn rollback_resumes_after_each_reverse_publication_boundary() {
        let target = Target::for_installation().unwrap();
        for point in [
            "restoring".to_owned(),
            format!("{}-moved", target.core),
            format!("{}-published", target.core),
            format!("{}-moved", target.companion),
            format!("{}-published", target.companion),
            "marker".into(),
            "terminal".into(),
        ] {
            let fixture = Fixture::new();
            // Both new executables and the new marker are live, with the
            // terminal journal phase still unpublished.
            fixture.kill_at("marker");
            fs::write(fixture.work.join("after").join(target.companion), "changed").unwrap();
            fixture.kill_at(&point);
            fixture.assert_recovery("before");
        }
    }

    #[test]
    fn editor_termination_preserves_the_existing_permission_choice() {
        for inherit in [false, true] {
            for boundary in ["editor-moved", "editor-published"] {
                let fixture = Fixture::with_registry(Some(inherit));
                fixture.kill_at(boundary);
                fixture.assert_recovery("after");
                let editor = fixture.registry.as_ref().unwrap().join("gev-editor");
                assert_eq!(
                    fs::read(editor.join("package").join(fixture.target.editor)).unwrap(),
                    b"new editor"
                );
                assert_eq!(editor.join(".inherit-environment").exists(), inherit);
            }
        }
        let fixture = Fixture::with_registry(None);
        fixture.kill_at("marker");
        fixture.assert_recovery("after");
        assert!(!fixture
            .registry
            .as_ref()
            .unwrap()
            .join("gev-editor")
            .exists());
    }

    #[test]
    fn failed_editor_move_restores_the_published_binaries() {
        let fixture = Fixture::with_registry(Some(true));
        let registry = fixture.registry.as_ref().unwrap();
        let work = editor::workspace(registry, &"fa".repeat(16));
        fs::create_dir(work.join("retired-apply")).unwrap();
        fixture.kill_at("terminal");
        fixture.assert_recovery("before");
        let editor = registry.join("gev-editor");
        assert_eq!(
            fs::read(editor.join("package").join(fixture.target.editor)).unwrap(),
            b"old editor"
        );
        assert_eq!(
            fs::read(editor.join(".inherit-environment")).unwrap(),
            b"inherit\r\n"
        );
    }

    /// The A9.2-era inventory shape, with a mandatory companion
    /// seal: the reader A9.3b must stay compatible with for
    /// full-set artifacts (and whose journals it must keep
    /// reading).
    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct LegacyInventory {
        core: FileSeal,
        companion: FileSeal,
        marker: FileSeal,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct LegacyImagePlan {
        before: Option<LegacyInventory>,
        after: LegacyInventory,
    }

    #[test]
    fn a92_image_plans_parse_and_full_set_plans_stay_legacy_readable() {
        // Build real inventories from files, then work with their
        // serialized form. For a full set the A9.3b serialization is
        // byte-identical in shape to A9.2's (same structs, same
        // field order; the companion table is present), so this
        // text is what an A9.2 journal or retained index holds.
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let home = Staging::new(&temp, "image-plan-compat").unwrap();
        let target = Target::for_installation().unwrap();
        let work = home.path();
        for (side, text) in [("before", "old"), ("after", "new")] {
            let dir = work.join(side);
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join(target.core), format!("{text} core")).unwrap();
            fs::write(dir.join(target.companion), format!("{text} rrg")).unwrap();
            fs::write(dir.join(MANIFEST), format!("{text} manifest")).unwrap();
        }
        let plan = ImagePlan::capture(work, target, Some(true), true).unwrap();
        let legacy_text = toml::to_string(&plan).unwrap();
        assert!(legacy_text.contains("[before.companion]"), "{legacy_text}");
        assert!(legacy_text.contains("[after.companion]"), "{legacy_text}");
        // The new reader parses the A9.2-format plan unchanged.
        let parsed: ImagePlan = toml::from_str(&legacy_text).unwrap();
        assert_eq!(parsed, plan);
        // And a legacy-shaped reader parses the new full-set plan
        // with identical seals (the rollback-to-previous-release
        // direction).
        let legacy: LegacyImagePlan = toml::from_str(&legacy_text).unwrap();
        assert_eq!(legacy.after.core, plan.after.core);
        assert_eq!(
            legacy.after.companion,
            plan.after.companion.clone().unwrap()
        );
        assert_eq!(
            legacy.before.unwrap().marker,
            plan.before.as_ref().unwrap().marker
        );
        // A subset plan omits the companion; the new reader accepts
        // it and the legacy reader refuses it — the documented
        // boundary, since a subset journal is only ever recovered
        // by the helper its own release provisioned (A9.2c D1).
        let subset = ImagePlan::capture(work, target, None, false).unwrap();
        let text = toml::to_string(&subset).unwrap();
        assert!(!text.contains("companion"), "{text}");
        let parsed: ImagePlan = toml::from_str(&text).unwrap();
        assert_eq!(parsed, subset);
        assert!(toml::from_str::<LegacyImagePlan>(&text).is_err());
    }

    #[test]
    fn interrupted_editor_rollback_restores_the_registration() {
        for boundary in ["editor-moved", "editor-published"] {
            let fixture = Fixture::with_registry(Some(true));
            fixture.kill_at("editor-published");
            let registry = fixture.registry.as_ref().unwrap();
            let work = editor::workspace(registry, &"fa".repeat(16));
            fs::write(
                work.join("after/package").join(fixture.target.editor),
                "changed",
            )
            .unwrap();
            fixture.kill_at(boundary);
            fixture.assert_recovery("before");
            assert_eq!(
                fs::read(
                    registry
                        .join("gev-editor/package")
                        .join(fixture.target.editor)
                )
                .unwrap(),
                b"old editor"
            );
        }
    }
}
