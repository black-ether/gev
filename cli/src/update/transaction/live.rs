//! Activation for the downloaded bundle and the two first-install front ends.

use super::{editor, images, recover_locked, recovery_name, retained, InstallLock, Journal, Phase};
use crate::extensions::{
    checked_metadata, copy_managed_file, publish_managed, registry_path, sync_managed_directory,
    update_registry_lock, RegistryClaim, Staging,
};
use crate::update::{
    archive, install_manifest, managed_config_root,
    seal::{BundleSeal, FileSeal},
    version_channel, Channel, InstallManifest, ManagedInstall, Target, MANIFEST, MAX_METADATA,
};
use ring::rand::{SecureRandom, SystemRandom};
use semver::Version;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

fn home() -> Result<PathBuf, String> {
    gev_ai::paths::home_dir_with(&|key| std::env::var_os(key))
        .ok_or_else(|| "cannot resolve the managed installation's home directory".to_owned())
}

/// Whether the live marker differs from the retained record's
/// after marker only in the editor package — the one field an
/// editor-only change legitimately rewrites while deliberately
/// preserving the record. The expected marker is reconstructed
/// from the record journal's own fields with the live editor
/// package substituted, so any other divergence, in content or
/// in bytes, fails the test.
fn marker_differs_only_in_editor(
    root: &Path,
    record: &Journal,
    images: &images::ImagePlan,
    live: &InstallManifest,
    target: Target,
) -> Result<bool, String> {
    let mut files = vec![target.core.to_string()];
    if images.after_companion() {
        files.push(target.companion.into());
    }
    let expected = InstallManifest {
        channel: record.channel,
        version: record.after_version.clone(),
        target: record.target.clone(),
        config_root: record.config_root.clone(),
        files,
        editor_package: live.editor_package.clone(),
    };
    let text = toml::to_string(&expected).map_err(|e| e.to_string())?;
    let live_seal = FileSeal::read(root, MANIFEST, MAX_METADATA)
        .map_err(|e| format!("cannot read transaction image {MANIFEST}: {e}"))?;
    Ok(FileSeal::of_bytes(text.as_bytes()) == live_seal)
}

pub(in crate::update) fn activate(
    lock: &InstallLock,
    before: &InstallManifest,
    next: &InstallManifest,
    bundle: &Path,
    seal: &BundleSeal,
) -> Result<(), String> {
    apply(lock, Some(before), next, Source::Release(bundle, seal), false)
}

enum Source<'a> {
    Local {
        binaries: &'a Path,
        editor: Option<&'a Path>,
    },
    Release(&'a Path, &'a BundleSeal),
    Backup(&'a Journal),
}

/// What this transaction does to the editor component, derived from
/// the before/after component sets and the source — never from the
/// bundle or the source directory alone, so an update cannot add or
/// remove the editor. Rollback stages the retained editor version
/// through the ordinary path (`installing` false): editor
/// membership is the user's current registration state, never the
/// retained generation's.
enum EditorIntent {
    /// Stage the editor package from this path. `installing` is true
    /// when the editor enters the set with this transaction (first
    /// install or a membership addition): registration then happens
    /// even though none is live.
    Install(PathBuf, bool),
    /// The editor leaves the set: plan its unregistration.
    Remove,
    None,
}

fn apply(
    lock: &InstallLock,
    previous: Option<&InstallManifest>,
    next: &InstallManifest,
    source: Source<'_>,
    adopt_replaced: bool,
) -> Result<(), String> {
    let target = Target::for_installation()?;
    lock.require_idle()?;
    let registry =
        registry_path(&next.config_root, true).map_err(|e| format!("extension registry: {e}"))?;
    let mut nonce = [0_u8; 16];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| "cannot allocate a transaction identity")?;
    let id: String = nonce
        .into_iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let registry_lock = update_registry_lock(
        &registry,
        RegistryClaim {
            id: id.clone(),
            install_root: lock.root.clone(),
        },
    )?;
    // Both locks are held and this transaction has staged nothing yet:
    // staging left by a killed predecessor in either root is abandoned.
    // A caller-owned stage (the downloaded update bundle) carries this
    // process's id and is never swept.
    super::sweep_install(&lock.root);
    super::sweep_registry(&registry);
    let retained = retained::load(&lock.root)?;
    // Managed-file ownership: the retained journal's after image is
    // the identity record of the state the last completed
    // transaction produced. A live managed binary that differs from
    // it was replaced outside a managed transaction; refuse, naming
    // the file, unless the caller explicitly adopted the
    // replacement (installer takeover).
    if !adopt_replaced {
        if let (Some(previous), Some(record)) = (previous, &retained) {
            if record.after_version == previous.version {
                if let Some(images) = &record.images {
                    if let Some(name) = images.record_mismatch(
                        &lock.root,
                        target,
                        previous.has_companion(target),
                    )? {
                        // The marker alone may legitimately differ:
                        // an editor-only change rewrites its editor
                        // package while deliberately preserving this
                        // record (Hana's B3). Tolerate exactly that
                        // divergence — reconstructed from the
                        // record itself — and nothing else.
                        let overlay_only = name == MANIFEST
                            && marker_differs_only_in_editor(
                                &lock.root, record, images, previous, target,
                            )?;
                        if !overlay_only {
                            return Err(format!(
                                "managed file {name} differs from the installation record; \
                                 it was replaced outside a managed transaction — restore \
                                 it, or re-run the installer with --take-over to adopt \
                                 the replacement"
                            ));
                        }
                    }
                }
            }
        }
    }
    let prev_editor = previous.is_some_and(|manifest| manifest.has_editor());
    let (binaries, intent) = match &source {
        Source::Local { binaries, editor } => {
            let intent = match editor {
                Some(path) if next.has_editor() => {
                    EditorIntent::Install(path.to_path_buf(), !prev_editor)
                }
                None if prev_editor && !next.has_editor() => EditorIntent::Remove,
                _ => EditorIntent::None,
            };
            (binaries.to_path_buf(), intent)
        }
        Source::Release(bundle, seal) => {
            // Stage the editor only when the prepared set actually
            // carries its payload: `prepare` leaves it out when no
            // managed editor is registered to update, and staging
            // from an absent payload would fail the transaction.
            let intent = if next.has_editor() && seal.has_editor() {
                EditorIntent::Install(bundle.join(archive::EDITOR_DIR), false)
            } else {
                EditorIntent::None
            };
            (bundle.join("bin"), intent)
        }
        Source::Backup(backup) => {
            let editor = backup
                .editor
                .as_ref()
                .map(|editor| editor.backup_package(&registry, &backup.id, target))
                .transpose()?
                .flatten();
            // Rollback stages the retained editor version through
            // the ordinary path only. Membership is not restored:
            // a registration the user removed stays removed, and
            // rollback() has already refused a cross-set generation,
            // so the Remove arm cannot arise here.
            let intent = match editor {
                Some(path) if next.has_editor() => EditorIntent::Install(path, false),
                _ => EditorIntent::None,
            };
            (
                retained::workspace(&lock.root, backup).join("before"),
                intent,
            )
        }
    };

    let stage = Staging::new(&lock.root, "prepare-transaction").map_err(|e| e.to_string())?;
    let before = stage.path().join("before");
    let after = stage.path().join("after");
    for path in [&before, &after] {
        fs::create_dir(path).map_err(|e| format!("cannot create transaction image: {e}"))?;
    }
    if let Some(previous) = previous {
        for name in previous.files.iter().map(String::as_str).chain([MANIFEST]) {
            copy_managed_file(&lock.root, &before, name)
                .map_err(|e| format!("cannot snapshot installed {name}: {e}"))?;
        }
    }
    for name in next.files.iter().map(String::as_str) {
        if matches!(source, Source::Local { .. }) {
            // Cargo hard-links its local build outputs into target/release.
            // The installer reads those explicit inputs into private files.
            let source = binaries.join(name);
            let destination = after.join(name);
            checked_metadata(&source, false)
                .and_then(|_| fs::copy(&source, &destination))
                .and_then(|_| fs::OpenOptions::new().write(true).open(&destination))
                .and_then(|file| file.sync_all())
                .map_err(|e| format!("cannot stage local build {name}: {e}"))?;
        } else {
            copy_managed_file(&binaries, &after, name)
                .map_err(|e| format!("cannot stage replacement {name}: {e}"))?;
        }
        archive::validate_native(&after.join(name))?;
    }
    write_synced(
        &after.join(MANIFEST),
        toml::to_string(next).map_err(|e| e.to_string())?.as_bytes(),
    )?;
    for path in [&before, &after, &stage.path().to_owned()] {
        sync_managed_directory(path)
            .map_err(|e| format!("cannot sync transaction snapshot: {e}"))?;
    }
    let images = images::ImagePlan::capture(
        stage.path(),
        target,
        previous.map(|manifest| manifest.has_companion(target)),
        next.has_companion(target),
    )?;
    if !images.matches_before(&lock.root, target)? {
        return Err("installation changed while taking its transaction snapshot".into());
    }

    // Editor staging exists only when the transaction touches the
    // editor component at all; non-member transactions skip it.
    let mut editor_stage: Option<Staging> = None;
    let editor = match &intent {
        EditorIntent::Install(package, installing) => {
            let stage = Staging::new(&registry, "prepare-editor").map_err(|e| e.to_string())?;
            let plan = editor::EditorPlan::stage(
                stage.path(),
                &registry,
                package,
                target,
                previous.map(|manifest| manifest.version.as_str()),
                &next.version,
                *installing,
            )?;
            if plan.is_none() && *installing {
                // Staging declined because a registration already
                // sits under the editor's name and is not the
                // managed package for this installation (an
                // alternative or a user's own copy). Writing the
                // manifest anyway would silently claim managed
                // membership over it (Hana's B3); refuse instead.
                return Err(
                    "a different editor package is already registered as gev-editor; \
                     the managed editor was not installed over it — remove that \
                     registration, or install without the editor component"
                        .into(),
                );
            }
            editor_stage = Some(stage);
            plan
        }
        EditorIntent::Remove => {
            let stage = Staging::new(&registry, "prepare-editor").map_err(|e| e.to_string())?;
            let plan = editor::EditorPlan::stage_removal(
                stage.path(),
                &registry,
                target,
                &previous
                    .ok_or("editor removal without a previous installation")?
                    .version,
            )?;
            editor_stage = Some(stage);
            plan
        }
        EditorIntent::None => None,
    };
    match &source {
        Source::Release(_, seal) => {
            let editor_path = editor
                .as_ref()
                .and(editor_stage.as_ref())
                .map(|stage| stage.path().join("after/package"));
            seal.verify_copies(&after, editor_path.as_deref(), target)?;
        }
        Source::Backup(backup) => {
            backup
                .images
                .as_ref()
                .ok_or("missing backup image plan")?
                .verify_backup_copies(&images)?;
            if let Some((before, after)) = backup.editor.as_ref().zip(editor.as_ref()) {
                before.verify_backup_copy(after)?;
            }
        }
        Source::Local { .. } => {}
    }
    let journal = Journal {
        schema: 1,
        id: id.clone(),
        phase: Phase::Prepared,
        channel: next.channel,
        target: next.target.clone(),
        config_root: next.config_root.clone(),
        before_version: previous.map(|manifest| manifest.version.clone()),
        after_version: next.version.clone(),
        registry_change: true,
        production: true,
        previous: retained.as_ref().and_then(retained::reference),
        images: Some(images),
        editor,
    };
    journal.validate()?;
    ensure_recovery(lock, &id)?;
    retained::directory(&lock.root)?;
    let workspace = retained::workspace(&lock.root, &journal);
    stage
        .publish(&workspace)
        .map_err(|e| format!("cannot publish transaction workspace: {e}"))?;
    if journal.editor.is_some() {
        let editor_stage = editor_stage
            .take()
            .ok_or("missing editor transaction staging")?;
        for path in ["before/package", "before", "after/package", "after"] {
            let dir = editor_stage.path().join(path);
            if dir.is_dir() {
                sync_managed_directory(&dir)
                    .map_err(|e| format!("cannot sync editor snapshot: {e}"))?;
            }
        }
        sync_managed_directory(editor_stage.path()).map_err(|e| e.to_string())?;
        editor_stage
            .publish(&editor::workspace(&registry, &journal.id))
            .map_err(|e| format!("cannot publish editor transaction workspace: {e}"))?;
    }
    lock.save(None, &journal)?;
    match recover_locked(lock, &journal, Some(&registry_lock))? {
        Phase::Committed => Ok(()),
        _ => Err("installation transaction restored the prior state".into()),
    }
}

pub(in crate::update) fn rollback(install: &ManagedInstall) -> Result<String, String> {
    let backup =
        retained::load(&install.root)?.ok_or("no previous managed installation is retained")?;
    if backup.channel != install.manifest.channel
        || backup.after_version != install.manifest.version
        || backup.config_root.canonicalize().ok()
            != install.manifest.config_root.canonicalize().ok()
    {
        return Err(
            "previous generation index does not match the installed channel and version".into(),
        );
    }
    let image = retained::workspace(&install.root, &backup).join("before");
    let marker = backup
        .images
        .as_ref()
        .ok_or("missing backup image plan")?
        .read_marker(&image, install.target, &backup, true)?
        .ok_or("previous generation has no managed marker")?;
    let mut prior: InstallManifest = crate::update::parse_toml(&marker, MANIFEST)?;
    if prior.files != install.manifest.files {
        return Err(
            "the retained generation belongs to a different component set; rollback \
             would change the installed components and is refused"
                .into(),
        );
    }
    if prior.editor_package != install.manifest.editor_package {
        // The editor overlay diverged after this generation was
        // retained — an editor-only change preserved it on purpose
        // (Hana's B3). Roll back the binaries only: the current
        // registration intent stands, and the manifest's editor
        // claim follows it, not the retained generation's.
        prior.editor_package = install.manifest.editor_package.clone();
    }
    apply(
        &install._lock,
        Some(&install.manifest),
        &prior,
        Source::Backup(&backup),
        false,
    )?;
    Ok(prior.version)
}

fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("cannot create transaction file: {e}"))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("cannot sync transaction file: {e}"))
}

/// The recovery helper is a byte copy of the one executable that may
/// create a journal: the core running this transaction. Before any
/// transaction intent is published, a missing, corrupted, substituted or
/// outdated helper is repaired to that exact image, so the helper that
/// survives a mid-swap failure is always the engine that wrote the
/// journal it must recover (the A9.2c compatibility contract in
/// docs/A9-PLAN.md). The install lock is held and no journal may be
/// unresolved: a helper an interrupted transaction still depends on is
/// never replaced. Any failure aborts the transaction before intent is
/// published, with the live installation untouched.
fn ensure_recovery(lock: &InstallLock, id: &str) -> Result<(), String> {
    lock.require_idle()?;
    let target = lock.root.join(recovery_name());
    let source =
        std::env::current_exe().map_err(|e| format!("cannot locate the recovery image: {e}"))?;
    let wanted = FileSeal::read_executable_path(&source)
        .map_err(|e| format!("cannot verify the recovery image: {e}"))?;
    let existing = match fs::symlink_metadata(&target) {
        Ok(_) => Some(
            checked_metadata(&target, false)
                .map_err(|e| format!("invalid recovery entry: {e}"))?,
        ),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("cannot inspect recovery entry: {e}")),
    };
    if existing.is_some() {
        if let Ok(seal) =
            FileSeal::read_executable(&lock.root, recovery_name())
        {
            if seal.same_bytes(&wanted) && archive::validate_native(&target).is_ok() {
                return Ok(());
            }
        }
    }
    // Stage and verify the replacement before displacing anything.
    let stage = Staging::new(&lock.root, "prepare-recovery").map_err(|e| e.to_string())?;
    let copy = stage.path().join(recovery_name());
    fs::copy(&source, &copy).map_err(|e| format!("cannot copy recovery image: {e}"))?;
    archive::validate_native(&copy)?;
    let staged = FileSeal::read_executable(stage.path(), recovery_name())
        .map_err(|e| format!("cannot verify the staged recovery image: {e}"))?;
    if !staged.same_bytes(&wanted) {
        return Err("staged recovery image does not match the transaction engine".into());
    }
    // sync_all is opened read/write for Windows FlushFileBuffers.
    fs::OpenOptions::new()
        .write(true)
        .open(&copy)
        .and_then(|file| file.sync_all())
        .map_err(|e| format!("cannot flush recovery image: {e}"))?;
    if existing.is_none() {
        return publish_managed(&copy, &target)
            .map_err(|e| format!("cannot publish independent recovery: {e}"));
    }
    // Displace the unusable helper under a transaction-owned retired name,
    // publish the verified copy, then delete the displaced file. A locked
    // displaced file (Windows) is left for the pending-cleanup retry; it is
    // not recovery data and its retention changes nothing.
    let retired = lock
        .root
        .join(format!(".gev-retired-{id}-apply-{}", recovery_name()));
    publish_managed(&target, &retired)
        .map_err(|e| format!("cannot displace the unusable recovery helper: {e}"))?;
    if let Err(e) = publish_managed(&copy, &target) {
        // Restore the displaced helper so the installation keeps whatever
        // recovery path it had; the transaction aborts either way.
        let _ = publish_managed(&retired, &target);
        return Err(format!("cannot publish independent recovery: {e}"));
    }
    if fs::remove_file(&retired).is_err() {
        retained::note_pending_cleanup(&lock.root)?;
    }
    Ok(())
}

pub(super) fn prepared_is_unchanged(
    lock: &InstallLock,
    journal: &Journal,
    registry: Option<&Path>,
) -> Result<bool, String> {
    let Some(images) = &journal.images else {
        return Ok(false);
    };
    let target = Target::for_installation()?;
    if !images.matches_before(&lock.root, target)? {
        return Ok(false);
    }
    if let Some((editor, registry)) = journal.editor.as_ref().zip(registry) {
        return editor.matches_before(registry, target);
    }
    Ok(true)
}

/// Parse the installer's component list (`core`, `core,rrg`,
/// `core,editor`, `core,rrg,editor`) into (companion, editor)
/// membership. gev is always a member; anything else is a usage
/// error.
fn parse_components(text: &str) -> Option<(bool, bool)> {
    let mut core = false;
    let mut companion = false;
    let mut editor = false;
    for part in text.split(',') {
        match part {
            "core" => core = true,
            "rrg" => companion = true,
            "editor" => editor = true,
            _ => return None,
        }
    }
    core.then_some((companion, editor))
}

pub(crate) fn install_command(args: &[OsString]) -> i32 {
    let is_takeover = |arg: &OsString| arg.to_str() == Some("takeover");
    let (channel, root, source, editor_package, components, takeover) = match args {
        [channel, root, source, editor_package] => {
            (channel, root, source, editor_package, None, false)
        }
        [channel, root, source, editor_package, fifth] if is_takeover(fifth) => {
            (channel, root, source, editor_package, None, true)
        }
        [channel, root, source, editor_package, components] => (
            channel,
            root,
            source,
            editor_package,
            Some(components),
            false,
        ),
        [channel, root, source, editor_package, components, sixth] if is_takeover(sixth) => (
            channel,
            root,
            source,
            editor_package,
            Some(components),
            true,
        ),
        _ => {
            eprintln!(
                "Usage: gev --managed-install <stable|dev> <bin-dir> <source-bin-dir> <editor-package|none> [components] [takeover]"
            );
            return 2;
        }
    };
    let channel = match channel.to_str() {
        Some("stable") => Channel::Stable,
        Some("dev") => Channel::Dev,
        _ => return 2,
    };
    let result = (|| {
        let target = Target::for_installation()?;
        let source = Path::new(source)
            .canonicalize()
            .map_err(|e| format!("local build source: {e}"))?;
        let invoking = std::env::current_exe()
            .and_then(|path| path.canonicalize())
            .map_err(|e| format!("cannot locate the installer source: {e}"))?;
        if source.join(target.core).canonicalize().ok().as_ref() != Some(&invoking) {
            return Err("run the managed installer from the supplied source gev binary".into());
        }
        let lock = InstallLock::acquire(Path::new(root))?;
        lock.require_idle()?;
        let home = home()?;
        #[cfg(windows)]
        let home = std::path::absolute(home).map_err(|e| format!("home directory: {e}"))?;
        #[cfg(unix)]
        let home = home
            .canonicalize()
            .map_err(|e| format!("home directory: {e}"))?;
        let config = home.join(".config").join(channel.config_name());
        let before = match fs::symlink_metadata(lock.root.join(MANIFEST)) {
            Ok(_) => Some(install_manifest(&lock.root)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("cannot inspect installation marker: {e}")),
        };
        let next =
            Version::parse(crate::VERSION).map_err(|_| "invalid installer source version")?;
        if version_channel(&next).is_none()
            || (channel == Channel::Stable && version_channel(&next) != Some(Channel::Stable))
        {
            return Err("installer source does not match the requested channel".into());
        }
        if let Some(before) = &before {
            let current =
                Version::parse(&before.version).map_err(|_| "invalid current install version")?;
            if current > next {
                return Err("installer refresh would downgrade the managed installation".into());
            }
            if before.channel != channel
                || before.target != target.triple
                || !before.set_is_valid(target)
                || before.config_root.canonicalize().ok().as_ref()
                    != Some(&managed_config_root(&home, channel)?)
            {
                return Err(
                    "install marker disagrees with the requested managed installation".into(),
                );
            }
        }
        // The component set: the installer's explicit list when one is
        // given (a membership change is an installer operation), the
        // existing set on a plain refresh, and the full set on a
        // first install through the legacy four-argument form.
        let (want_companion, want_editor) = match components {
            Some(text) => text
                .to_str()
                .and_then(parse_components)
                .ok_or("invalid component list (expected e.g. core,rrg,editor)")?,
            None => match &before {
                Some(before) => (before.has_companion(target), before.has_editor()),
                None => (true, true),
            },
        };
        let editor_path = if want_editor {
            let path = Path::new(editor_package);
            if editor_package.to_str() == Some("none") {
                return Err("the editor is in the component set but no editor package was given".into());
            }
            Some(path)
        } else {
            None
        };
        let mut files = vec![target.core.to_string()];
        if want_companion {
            files.push(target.companion.into());
        }
        let after = InstallManifest {
            channel,
            version: next.to_string(),
            target: target.triple.into(),
            config_root: config,
            files,
            editor_package: if want_editor {
                "gev-editor".into()
            } else {
                String::new()
            },
        };
        // Adding the companion over a file no managed record owns
        // is refused, naming the file: the installer never moves,
        // renames or deletes a file it does not own — displacement
        // before transaction intent is published would strand the
        // user's file outside any journal if the install then
        // failed or was killed (Hana's B2). Moving the file away
        // is the user's explicit act. `--take-over` does not apply
        // here; it only adopts a replaced *managed* file (below,
        // in `apply`).
        if want_companion && !before.as_ref().is_some_and(|b| b.has_companion(target)) {
            let stray = lock.root.join(target.companion);
            if fs::symlink_metadata(&stray).is_ok() {
                return Err(format!(
                    "an unmanaged {} already exists at {}; the installer never \
                     moves files it does not own — move it away yourself, \
                     then re-run the installer",
                    target.companion,
                    stray.display()
                ));
            }
        }
        apply(
            &lock,
            before.as_ref(),
            &after,
            Source::Local {
                binaries: &source,
                editor: editor_path,
            },
            takeover,
        )
    })();
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("gev: installation: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::transaction::JOURNAL;

    const ID: &str = "ab0000000000000000000000000000cd";

    struct Fixture {
        _home: Staging,
        root: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            // Unique operation name per instance: parallel tests
            // share the process id in Staging names and can share
            // the nonce's clock tick (see the editor fixture).
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let operation = format!(
                "recovery-helper-test-{}",
                SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            );
            let temp = std::env::temp_dir().canonicalize().unwrap();
            let home = Staging::new(&temp, &operation).unwrap();
            let root = home.path().join("install");
            fs::create_dir(&root).unwrap();
            Self { _home: home, root }
        }

        fn helper(&self) -> PathBuf {
            self.root.join(recovery_name())
        }

        fn lock(&self) -> InstallLock {
            InstallLock::acquire(&self.root).unwrap()
        }

        fn engine_seal(&self) -> FileSeal {
            FileSeal::read_executable_path(&std::env::current_exe().unwrap()).unwrap()
        }

        fn helper_seal(&self) -> FileSeal {
            FileSeal::read_executable(&self.root, recovery_name()).unwrap()
        }

        fn retired_entries(&self) -> usize {
            fs::read_dir(&self.root)
                .unwrap()
                .filter_map(|entry| entry.ok())
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| name.starts_with(".gev-retired-"))
                })
                .count()
        }
    }

    #[test]
    fn missing_helper_is_provisioned_from_the_transaction_engine() {
        let fixture = Fixture::new();
        ensure_recovery(&fixture.lock(), ID).unwrap();
        assert!(fixture
            .helper_seal()
            .same_bytes(&fixture.engine_seal()));
        archive::validate_native(&fixture.helper()).unwrap();
    }

    #[test]
    fn truncated_and_substituted_helpers_are_repaired_before_intent() {
        let fixture = Fixture::new();
        let engine = std::env::current_exe().unwrap();
        // Hana's D1 reproductions: a 128-byte truncated helper (valid
        // header, unrunnable) and a different executable in its place.
        let bytes = fs::read(&engine).unwrap();
        fs::write(fixture.helper(), &bytes[..128]).unwrap();
        ensure_recovery(&fixture.lock(), ID).unwrap();
        assert!(fixture
            .helper_seal()
            .same_bytes(&fixture.engine_seal()));
        assert_eq!(fixture.retired_entries(), 0);

        let mut substituted = bytes.clone();
        substituted.extend_from_slice(b"A9.2c-outdated");
        fs::write(fixture.helper(), &substituted).unwrap();
        assert!(!fixture
            .helper_seal()
            .same_bytes(&fixture.engine_seal()));
        ensure_recovery(&fixture.lock(), ID).unwrap();
        assert!(fixture
            .helper_seal()
            .same_bytes(&fixture.engine_seal()));
        assert_eq!(fixture.retired_entries(), 0);
    }

    #[test]
    fn identical_helper_is_kept_not_replaced() {
        let fixture = Fixture::new();
        ensure_recovery(&fixture.lock(), ID).unwrap();
        #[cfg(unix)]
        let inode = {
            use std::os::unix::fs::MetadataExt;
            fs::metadata(fixture.helper()).unwrap().ino()
        };
        ensure_recovery(&fixture.lock(), ID).unwrap();
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::MetadataExt::ino(&fs::metadata(fixture.helper()).unwrap()),
            inode
        );
        assert!(fixture
            .helper_seal()
            .same_bytes(&fixture.engine_seal()));
    }

    #[test]
    fn helper_is_never_replaced_while_a_journal_is_unresolved() {
        let fixture = Fixture::new();
        let engine = std::env::current_exe().unwrap();
        let mut outdated = fs::read(&engine).unwrap();
        outdated.extend_from_slice(b"A9.2c-outdated");
        fs::write(fixture.helper(), &outdated).unwrap();
        fs::write(fixture.root.join(JOURNAL), b"unresolved").unwrap();
        let error = ensure_recovery(&fixture.lock(), ID).unwrap_err();
        assert!(error.contains("pending"), "{error}");
        // The helper the interrupted transaction depends on is untouched.
        assert_eq!(fs::read(fixture.helper()).unwrap(), outdated);
    }

    #[test]
    fn engine_seal_reads_a_hard_linked_source_image() {
        // The installer runs from a Cargo build directory, where the
        // source gev is hard-linked into the build cache; the managed
        // opener refuses such files, so the engine seal must not use it.
        let fixture = Fixture::new();
        let engine = std::env::current_exe().unwrap();
        if fs::hard_link(&engine, fixture.root.join("linked-gev")).is_err() {
            return; // Different filesystems: nothing to prove here.
        }
        assert!(FileSeal::read_executable(&fixture.root, "linked-gev").is_err());
        assert!(FileSeal::read_executable_path(&fixture.root.join("linked-gev"))
            .unwrap()
            .same_bytes(&fixture.engine_seal()));
    }

    #[test]
    fn unprovisionable_helper_aborts_without_touching_the_entry() {
        let fixture = Fixture::new();
        fs::create_dir(fixture.helper()).unwrap();
        assert!(ensure_recovery(&fixture.lock(), ID).is_err());
        assert!(fixture.helper().is_dir());
    }
}
