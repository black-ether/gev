//! Journal-bound binary reconciliation. Registry replacement joins this
//! transaction before the production updater or installers activate it.

use super::{InstallLock, Journal, Phase};
use crate::extensions::{checked_metadata, open_managed_file, publish_managed, Staging};
use crate::update::{
    archive::MAX_EXECUTABLE, parse_toml, read_limited, seal::FileSeal, InstallManifest, Target,
    MANIFEST, MAX_METADATA,
};
use gev_ai::persist::{transact_bytes, TransactOpts};
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::path::Path;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ImagePlan {
    before: Inventory,
    after: Inventory,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    core: FileSeal,
    companion: FileSeal,
    marker: FileSeal,
}

impl Inventory {
    fn read(root: &Path, target: Target) -> Result<Self, String> {
        let read = |name, limit| {
            FileSeal::read(root, name, limit)
                .map_err(|e| format!("cannot read transaction image {name}: {e}"))
        };
        Ok(Self {
            core: read(target.core, MAX_EXECUTABLE)?,
            companion: read(target.companion, MAX_EXECUTABLE)?,
            marker: read(MANIFEST, MAX_METADATA)?,
        })
    }
}

impl ImagePlan {
    fn read_marker(
        &self,
        image: &Path,
        target: Target,
        journal: &Journal,
        restore: bool,
    ) -> Result<Vec<u8>, String> {
        let (expected, version) = if restore {
            (
                &self.before,
                journal
                    .before_version
                    .as_deref()
                    .ok_or("missing before version")?,
            )
        } else {
            (&self.after, journal.after_version.as_str())
        };
        if Inventory::read(image, target)? != *expected {
            return Err("transaction image snapshots changed".into());
        }
        let mut file = open_managed_file(image, MANIFEST)
            .map_err(|e| format!("cannot open snapshotted install marker: {e}"))?;
        let bytes = read_limited(&mut file, MAX_METADATA, MANIFEST)?;
        let marker: InstallManifest = parse_toml(&bytes, MANIFEST)?;
        if FileSeal::of_bytes(&bytes) != expected.marker
            || marker.version != version
            || marker.target != target.triple
            || marker.channel != journal.channel
            || marker.config_root.canonicalize().ok() != journal.config_root.canonicalize().ok()
            || marker.files != [target.core, target.companion]
            || marker.editor_package != "gev-editor"
        {
            return Err("snapshotted install marker disagrees with the journal".into());
        }
        Ok(bytes)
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
    let target = Target::native()?;
    let work = install
        .root
        .join(format!(".gev-transaction-{}", journal.id));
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
        (&plan.before, &plan.after)
    } else {
        (&plan.after, &plan.before)
    };
    let live_marker = FileSeal::read(&install.root, MANIFEST, MAX_METADATA)
        .map_err(|e| format!("cannot inspect managed install marker: {e}"))?;
    if live_marker != desired.marker && live_marker != alternative.marker {
        return Err("managed install marker changed outside the journal".into());
    }
    for (name, wanted, other) in [
        (target.core, &desired.core, &alternative.core),
        (target.companion, &desired.companion, &alternative.companion),
    ] {
        replace_image(&install.root, image, journal, name, wanted, other, boundary)?;
    }
    if let Some((editor, registry)) = editor {
        editor.reconcile(registry, journal, target, boundary)?;
    }
    // Compare inside the existing atomic persistence operation. There is no
    // gap with an absent managed marker while either executable is in flight.
    transact_bytes(
        &install.root.join(MANIFEST),
        &TransactOpts::default(),
        |current| {
            let found = current
                .map(FileSeal::of_bytes)
                .ok_or("managed install marker disappeared")?;
            if found == desired.marker {
                return Ok(None);
            }
            if found != alternative.marker {
                return Err("managed install marker changed outside the journal");
            }
            Ok(Some(marker))
        },
    )
    .map_err(|e| format!("cannot publish managed install marker: {e}"))?;
    boundary("marker");
    Ok(())
}

fn replace_image(
    root: &Path,
    source: &Path,
    journal: &Journal,
    name: &str,
    desired: &FileSeal,
    alternative: &FileSeal,
    boundary: &impl Fn(&str),
) -> Result<(), String> {
    let row = |name: &str| match FileSeal::read(root, name, MAX_EXECUTABLE) {
        Ok(seal) => Ok(Some(seal)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot inspect transaction image {name}: {e}")),
    };
    let current = row(name)?;
    if current.as_ref() == Some(desired) {
        return Ok(());
    }
    if current.as_ref().is_some_and(|seal| seal != alternative) {
        return Err(format!(
            "live image {name} disagrees with the update journal"
        ));
    }
    let retired_name = |direction| format!(".gev-retired-{}-{direction}-{name}", journal.id);
    let forward = retired_name("apply");
    let reverse = retired_name("restore");
    if current.is_none()
        && ![row(&forward)?, row(&reverse)?].iter().any(|seal| {
            seal.as_ref()
                .is_some_and(|seal| seal == desired || seal == alternative)
        })
    {
        return Err(format!(
            "live image {name} is missing without a recorded displacement"
        ));
    }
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
    if FileSeal::read(scratch.path(), name, MAX_EXECUTABLE).map_err(|e| e.to_string())? != *desired
    {
        return Err(format!("replacement image {name} changed during staging"));
    }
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
    publish_managed(&staged, &live).map_err(|e| format!("cannot publish {name}: {e}"))?;
    boundary(&format!("{name}-published"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::{registry_path, update_registry_lock, RegistryClaim};
    use crate::update::transaction::{editor, recover_at, Channel, JOURNAL};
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
        stop("applying");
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
            guard.require_claim().unwrap();
            guard
        });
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
    }

    impl Fixture {
        fn new() -> Self {
            Self::make(None)
        }

        fn with_registry(inherit: Option<bool>) -> Self {
            Self::make(Some(inherit))
        }

        fn make(registration: Option<Option<bool>>) -> Self {
            let temp = std::env::temp_dir().canonicalize().unwrap();
            let home = Staging::new(&temp, "image-crash").unwrap();
            let root = home.path().join("install");
            let config = home.path().join(".config/gev");
            let id = "fa".repeat(16);
            let work = root.join(format!(".gev-transaction-{id}"));
            let target = Target::native().unwrap();
            fs::create_dir_all(&config).unwrap();
            for (side, version) in [("before", "1.0.0"), ("after", "1.1.0")] {
                let image = work.join(side);
                fs::create_dir_all(&image).unwrap();
                fs::write(image.join(target.core), format!("{version} core")).unwrap();
                fs::write(image.join(target.companion), format!("{version} rrg")).unwrap();
                let manifest = InstallManifest {
                    channel: Channel::Stable,
                    version: version.into(),
                    target: target.triple.into(),
                    config_root: config.clone(),
                    files: vec![target.core.into(), target.companion.into()],
                    editor_package: "gev-editor".into(),
                };
                fs::write(image.join(MANIFEST), toml::to_string(&manifest).unwrap()).unwrap();
            }
            for name in [target.core, target.companion, MANIFEST] {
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
                if let Some(inherit) = registration.flatten() {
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
                after_version: "1.1.0".into(),
                registry_change: registry.is_some(),
                images: Some(ImagePlan {
                    before: Inventory::read(&work.join("before"), target).unwrap(),
                    after: Inventory::read(&work.join("after"), target).unwrap(),
                }),
                editor,
            };
            let lock = InstallLock::acquire(&root).unwrap();
            lock.save(None, &journal).unwrap();
            if let Some(registry) = &registry {
                let owner = RegistryClaim {
                    id: journal.id.clone(),
                    install_root: lock.root.clone(),
                };
                update_registry_lock(registry, owner)
                    .unwrap()
                    .claim()
                    .unwrap();
            }
            let prepared = journal.clone();
            journal.phase = Phase::Applying;
            lock.save(Some(&prepared), &journal).unwrap();
            Self {
                home,
                root,
                work,
                target,
                registry,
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
            assert!(self.root.join(JOURNAL).exists());
        }

        fn assert_recovery(&self, outcome: &str) {
            assert!(recover_at(&self.root, self.home.path()).unwrap());
            assert!(!recover_at(&self.root, self.home.path()).unwrap());
            assert_eq!(
                Inventory::read(&self.root, self.target).unwrap(),
                Inventory::read(&self.work.join(outcome), self.target).unwrap()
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
    fn interrupted_image_transaction_resumes_after_each_publication_boundary() {
        let target = Target::native().unwrap();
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

    #[test]
    fn invalid_prior_snapshot_blocks_writes_before_recovery() {
        let fixture = Fixture::new();
        let active = Inventory::read(&fixture.root, fixture.target).unwrap();
        fs::write(
            fixture.work.join("before").join(fixture.target.core),
            "changed",
        )
        .unwrap();
        assert!(recover_at(&fixture.root, fixture.home.path())
            .unwrap_err()
            .contains("snapshots changed"));
        assert_eq!(
            Inventory::read(&fixture.root, fixture.target).unwrap(),
            active
        );
        assert!(fixture.root.join(JOURNAL).exists());
    }

    #[test]
    fn rollback_resumes_after_each_reverse_publication_boundary() {
        let target = Target::native().unwrap();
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
