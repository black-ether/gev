//! The single retained activation and retryable tombstone cleanup.

use super::{editor, InstallLock, Journal, Phase, INSTALL_LOCK};
use crate::extensions::{
    checked_metadata, open_managed_file, sidecar_lock, sync_managed_directory,
};
use crate::update::{
    parse_toml, read_limited, version_channel, Target, MAX_METADATA,
};
use gev_ai::persist::{create_new_file, transact, TransactOpts};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const INDEX: &str = "backup/previous.toml";
const CLEANUP: &str = ".gev-pending-cleanup";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Previous {
    id: String,
    version: String,
}

impl Previous {
    pub(super) fn valid_for(&self, journal: &Journal) -> bool {
        self.id.len() == 32
            && self.id.bytes().all(|byte| byte.is_ascii_hexdigit())
            && self.id != journal.id
            && self.version.len() <= 64
            && Version::parse(&self.version)
                .ok()
                .and_then(|v| version_channel(&v))
                .is_some_and(|channel| {
                    journal.channel == crate::update::Channel::Dev || channel == journal.channel
                })
    }
}

pub(super) fn reference(journal: &Journal) -> Option<Previous> {
    journal.before_version.as_ref().map(|version| Previous {
        id: journal.id.clone(),
        version: version.clone(),
    })
}

fn backup_path(root: &Path, version: &str, id: &str) -> PathBuf {
    root.join("backup").join(format!("{version}-{id}"))
}

pub(super) fn workspace(root: &Path, journal: &Journal) -> PathBuf {
    if journal.production {
        backup_path(
            root,
            journal.before_version.as_deref().unwrap_or("initial"),
            &journal.id,
        )
    } else {
        root.join(format!(".gev-transaction-{}", journal.id))
    }
}

pub(super) fn directory(root: &Path) -> Result<(), String> {
    let path = root.join("backup");
    match fs::create_dir(&path) {
        Ok(()) => sync_managed_directory(root),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            checked_metadata(&path, true).map(|_| ())
        }
        Err(e) => Err(e),
    }
    .map_err(|e| format!("installation backup directory: {e}"))
}

pub(super) fn load(root: &Path) -> Result<Option<Journal>, String> {
    let mut file = match open_managed_file(root, INDEX) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot open previous installation index: {e}")),
    };
    let journal: Journal = parse_toml(&read_limited(&mut file, MAX_METADATA, INDEX)?, INDEX)?;
    journal.validate()?;
    if !journal.production || journal.phase != Phase::Committed || journal.before_version.is_none()
    {
        return Err("invalid previous installation index".into());
    }
    Ok(Some(journal))
}

pub(super) fn finalize(
    lock: &InstallLock,
    journal: &Journal,
    registry: Option<&Path>,
    boundary: &impl Fn(&str),
) -> Result<(), String> {
    if !journal.production {
        return Ok(());
    }
    let root = &lock.root;
    let work = workspace(root, journal);
    if journal.phase == Phase::Committed && journal.before_version.is_some() {
        directory(root)?;
        // Classification comes from the journal's own image plan —
        // durable data that survives every interruption of this
        // finalization — never from files inside the workspace
        // being pruned, whose loss mid-cleanup would misclassify
        // the transaction on the recovery re-run (Hana's B1). Only
        // binary membership counts: the editor is an overlay on
        // the binary set, not a member of it (Hana's B3).
        let membership_change = binary_membership_changed(journal);
        let old = load(root)?;
        // An editor-only transaction — same version, identical
        // binary images, and a change confined to the editor
        // overlay (the marker's editor package or the registration
        // itself) — must not displace the retained core generation
        // with a same-version one: the existing index and its
        // workspace stay exactly as they are. A plain same-version
        // refresh changes nothing at all and is NOT editor-only:
        // it retains normally. (An index already naming this
        // journal was written by an older build's finalization and
        // is left to the ordinary retained path below.)
        let editor_only = !membership_change
            && old.as_ref() != Some(journal)
            && binaries_unchanged(journal)
            && overlay_changed(journal);
        let mut invalidated = false;
        if old.as_ref() != Some(journal) {
            // A missing index under a membership change is this
            // transaction's own earlier invalidation, re-entered by
            // recovery: `journal.previous` records the generation
            // that was there. Any other disagreement between the
            // index and the journal is an outside change.
            if old.is_some() || !membership_change {
                if old.as_ref().and_then(reference) != journal.previous {
                    return Err(
                        "previous generation index changed outside the transaction".into(),
                    );
                }
            }
            if membership_change {
                if old.is_some() {
                    // Invalidate before pruning any workspace, so an
                    // interruption never leaves the index naming a
                    // generation whose files are gone.
                    remove_index(root)?;
                }
                // A generation was retained before this change
                // (the journal records it) and is now discarded —
                // by this run or by the interrupted one it resumes.
                invalidated = journal.previous.is_some();
            } else if !editor_only {
                let data = toml::to_string(journal).map_err(|e| e.to_string())?;
                transact(&root.join(INDEX), &TransactOpts::default(), |_| {
                    Ok::<_, std::convert::Infallible>(Some(data))
                })
                .map_err(|e| format!("cannot retain previous installation: {e}"))?;
                sync_managed_directory(&root.join("backup")).map_err(|e| e.to_string())?;
            }
        } else if membership_change {
            // An index naming this journal was written by a build
            // that retained across membership changes; invalidate it.
            remove_index(root)?;
            invalidated = true;
        }
        boundary("backup-index");
        remove_workspace(&work.join("after"))?;
        if let Some(registry) = registry.filter(|_| journal.editor.is_some()) {
            remove_workspace(&editor::workspace(registry, &journal.id).join("after"))?;
            if membership_change || editor_only {
                // Not retained: the whole editor workspace goes,
                // including its before snapshot and retired copies.
                if let Err(e) = remove_workspace(&editor::workspace(registry, &journal.id)) {
                    eprintln!("gev: displaced editor cleanup deferred: {e}");
                }
            } else {
                // The displaced editor is a third copy of a registration that
                // survives as the retained `before` snapshot and the live
                // registration; drop it now the transaction is durable.
                editor::remove_redundant_retired(registry, journal, Target::for_installation()?);
            }
        }
        if membership_change || editor_only {
            // This generation is not retained either: its before
            // image is pruned with the rest of the workspace. For
            // an editor-only change the retained generation is a
            // different journal's workspace and is untouched.
            remove_workspace(&work.join("before"))?;
            remove_workspace(&work)?;
            if invalidated {
                eprintln!(
                    "gev: note: the component set changed; the previous rollback \
                     generation was discarded, and rollback across this change \
                     is not available."
                );
            }
        }
        if !editor_only {
            if let Some(previous) = &journal.previous {
                remove_workspace(&backup_path(root, &previous.version, &previous.id))?;
                boundary("backup-pruned");
                if let Some(registry) = registry {
                    // An externally open old editor can delay registry cleanup.
                    if let Err(e) = remove_workspace(&editor::workspace(registry, &previous.id)) {
                        eprintln!("gev: previous editor backup cleanup deferred: {e}");
                    }
                }
            }
        }
    } else {
        remove_workspace(&work)?;
        if let Some(registry) = registry.filter(|_| journal.editor.is_some()) {
            let workspace = editor::workspace(registry, &journal.id);
            remove_workspace(&workspace.join("before"))?;
            remove_workspace(&workspace.join("after"))?;
            if let Err(e) = remove_workspace(&workspace) {
                eprintln!("gev: displaced editor cleanup deferred: {e}");
            }
        }
    }
    note_pending_cleanup(root)?;
    boundary("retired-marker");
    clean_retired(root, Target::for_installation()?)?;
    boundary("retired-cleanup");
    Ok(())
}

/// Whether a committed transaction changed the binary component
/// set, from the journal's image plan: the companion seal is
/// present in an image exactly when the companion is a member of
/// that image's set. Editor registration is an overlay and never
/// counts as binary membership.
fn binary_membership_changed(journal: &Journal) -> bool {
    journal.images.as_ref().is_some_and(|images| {
        images.before_companion().is_some_and(|before| before != images.after_companion())
    })
}

/// Whether a committed transaction left every binary byte-identical
/// — same version, same core and companion seals — so only the
/// marker or the editor overlay changed.
fn binaries_unchanged(journal: &Journal) -> bool {
    journal.before_version.as_deref() == Some(journal.after_version.as_str())
        && journal
            .images
            .as_ref()
            .is_some_and(|images| images.same_binaries())
}

/// Whether the transaction's change is in the editor overlay: the
/// marker's editor package flipped, or the editor plan changes the
/// registration. Together with unchanged binaries this is what
/// makes a transaction editor-only — a transaction that changed
/// nothing anywhere is an ordinary refresh and retains normally.
fn overlay_changed(journal: &Journal) -> bool {
    let marker_changed = journal
        .images
        .as_ref()
        .is_some_and(|images| !images.same_marker());
    let registration_changed = journal
        .editor
        .as_ref()
        .is_some_and(|plan| plan.changes_registration());
    marker_changed || registration_changed
}

fn remove_index(root: &Path) -> Result<(), String> {
    match fs::remove_file(root.join(INDEX)) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("cannot invalidate the previous installation index: {e}")),
    }
    sync_managed_directory(&root.join("backup")).map_err(|e| e.to_string())
}

fn remove_workspace(path: &Path) -> Result<(), String> {
    match checked_metadata(path, true) {
        Ok(_) => fs::remove_dir_all(path)
            .map_err(|e| format!("cannot clean transaction workspace {}: {e}", path.display())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!(
            "cannot inspect transaction workspace {}: {e}",
            path.display()
        )),
    }
}

/// Record that displaced images await deletion, so a later invocation
/// retries after a Windows process releases its mapped image. An existing
/// marker is the same fact, not an error.
pub(super) fn note_pending_cleanup(root: &Path) -> Result<(), String> {
    create_new_file(&root.join(CLEANUP), b"retired images\n")
        .map(|_| ())
        .map_err(|e| format!("cannot record retired image cleanup: {e}"))
}

fn clean_retired(root: &Path, target: Target) -> Result<(), String> {
    let recovery = super::recovery_name();
    let mut pending = false;
    for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let valid = name
            .to_str()
            .and_then(|name| name.strip_prefix(".gev-retired-"))
            .and_then(|name| name.split_once('-'))
            .is_some_and(|(id, role)| {
                id.len() == 32
                    && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                    && ["apply-", "restore-"].into_iter().any(|direction| {
                        role.strip_prefix(direction).is_some_and(|name| {
                            name == target.core || name == target.companion || name == recovery
                        })
                    })
            });
        if valid {
            match checked_metadata(&entry.path(), false).and_then(|_| fs::remove_file(entry.path()))
            {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(_) => pending = true,
            }
        }
    }
    if !pending {
        match fs::remove_file(root.join(CLEANUP)) {
            Ok(()) => sync_managed_directory(root).map_err(|e| e.to_string())?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot clear retired image marker: {e}")),
        }
    }
    Ok(())
}

pub(super) fn cleanup_at_startup(root: &Path) {
    if checked_metadata(&root.join(CLEANUP), false).is_err() {
        return;
    }
    let Ok(_guard) = sidecar_lock(&root.join(INSTALL_LOCK), Duration::ZERO) else {
        return;
    };
    if super::require_idle(root).is_ok() {
        if let Ok(target) = Target::for_installation() {
            let _ = clean_retired(root, target);
        }
    }
}
