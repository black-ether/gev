//! Managed editor snapshots on the registry filesystem.

use super::{Journal, Phase};
use crate::extensions::{
    checked_metadata, copy_managed_file, open_managed_file, publish_managed, Staging,
};
use crate::update::{
    archive::validate_editor,
    read_limited,
    seal::FileSeal,
    Target, MAX_METADATA,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const EDITOR: &str = "gev-editor";
const PACKAGE: &str = "package";
const MANIFEST: &str = "package/extension.toml";
const INHERIT: &str = ".inherit-environment";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EditorPlan {
    before: Option<Registration>,
    after: Option<Registration>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    manifest: FileSeal,
    executable: FileSeal,
    inherit: Option<FileSeal>,
}

impl Registration {
    fn read(path: &Path, target: Target) -> Result<Option<Self>, String> {
        match checked_metadata(path, true) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("invalid editor registration path: {e}")),
        }
        let inherit = match open_managed_file(path, INHERIT) {
            Ok(mut file) => {
                let bytes = read_limited(&mut file, 32, "editor environment permission")?;
                if bytes != b"inherit\n" && bytes != b"inherit\r\n" {
                    return Err("invalid editor environment permission".into());
                }
                Some(FileSeal::of_bytes(&bytes))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("cannot read editor environment permission: {e}")),
        };
        let mut names = vec![PACKAGE];
        if inherit.is_some() {
            names.push(INHERIT);
        }
        check_names(path, &names)?;
        checked_metadata(&path.join(PACKAGE), true)
            .map_err(|e| format!("invalid editor package path: {e}"))?;
        check_names(&path.join(PACKAGE), &["extension.toml", target.editor])?;
        Ok(Some(Self {
            manifest: FileSeal::read(path, MANIFEST, MAX_METADATA)
                .map_err(|e| format!("cannot verify editor manifest: {e}"))?,
            executable: FileSeal::read_executable(path, &format!("{PACKAGE}/{}", target.editor))
                .map_err(|e| format!("cannot verify editor executable: {e}"))?,
            inherit,
        }))
    }

    fn copy_to(&self, source: &Path, destination: &Path, target: Target) -> Result<(), String> {
        let mut entries = vec![MANIFEST.to_owned(), format!("{PACKAGE}/{}", target.editor)];
        if self.inherit.is_some() {
            entries.push(INHERIT.into());
        }
        for relative in entries {
            copy_managed_file(source, destination, &relative)
                .map_err(|e| format!("cannot stage registered editor member {relative}: {e}"))?;
        }
        if Registration::read(destination, target)?.as_ref() != Some(self) {
            return Err("editor registration changed while being staged".into());
        }
        Ok(())
    }
}

fn check_names(path: &Path, names: &[&str]) -> Result<(), String> {
    let entries =
        fs::read_dir(path).map_err(|e| format!("cannot inspect editor registration: {e}"))?;
    let mut count = 0;
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot inspect editor registration member: {e}"))?;
        if !entry
            .file_name()
            .to_str()
            .is_some_and(|name| names.contains(&name))
        {
            return Err("editor registration contains a member outside the managed package".into());
        }
        count += 1;
    }
    if count != names.len() {
        return Err("editor registration is missing a managed member".into());
    }
    Ok(())
}

pub(super) fn workspace(registry: &Path, id: &str) -> PathBuf {
    registry.join(format!(".gev-editor-transaction-{id}"))
}

/// Whether the live registration is the managed editor package for
/// `version` — the one an update transaction would actually stage
/// and replace. An absent registration, an alternative package and
/// an incompatible one all answer false, mirroring the cases where
/// `EditorPlan::stage` declines on the update path; the updater
/// uses this to skip downloading an editor payload no managed
/// editor will consume (Hana's B3).
pub(in crate::update) fn managed_registered(registry: &Path, target: Target, version: &str) -> bool {
    validate_editor(&registry.join(EDITOR).join(PACKAGE), target, version).is_ok()
}

impl EditorPlan {
    /// Whether this plan changes the live registration at all —
    /// the overlay half of finalization's editor-only test.
    pub(super) fn changes_registration(&self) -> bool {
        self.before != self.after
    }

    pub(super) fn backup_package(
        &self,
        registry: &Path,
        id: &str,
        target: Target,
    ) -> Result<Option<PathBuf>, String> {
        self.verify(registry, id, target, true)?;
        Ok(self.before.as_ref().map(|_| workspace(registry, id).join("before/package")))
    }

    pub(super) fn verify_backup_copy(&self, next: &Self) -> Result<(), String> {
        if self.before.as_ref().zip(next.after.as_ref()).is_some_and(|(before, after)| {
            before.manifest == after.manifest && before.executable == after.executable
        }) {
            Ok(())
        } else {
            Err("replacement editor disagrees with the retained snapshot".into())
        }
    }
    pub(super) fn matches_before(&self, registry: &Path, target: Target) -> Result<bool, String> {
        Ok(Registration::read(&registry.join(EDITOR), target)? == self.before)
    }

    pub(super) fn stage(
        staging: &Path,
        registry: &Path,
        source: &Path,
        target: Target,
        current: Option<&str>,
        next: &str,
        installing: bool,
    ) -> Result<Option<Self>, String> {
        let live = registry.join(EDITOR);
        let before = match checked_metadata(&live, true) {
            Ok(_) => {
                // An explicitly installed alternative stays in place, as does
                // a user package on an otherwise fresh managed install.
                let Some(version) = current else {
                    return Ok(None);
                };
                if validate_editor(&live.join(PACKAGE), target, version).is_err() {
                    return Ok(None);
                }
                Registration::read(&live, target)?
            }
            // A managed install whose editor is not registered keeps it
            // that way across updates — registration is user-controlled.
            // An explicit installation (first install, a membership
            // addition, or a rollback restoring a generation that had
            // the editor) is the exception: it registers from source.
            Err(e) if e.kind() == io::ErrorKind::NotFound && current.is_some() && !installing => {
                return Ok(None)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("cannot inspect the registered editor: {e}")),
        };
        if let Some(before) = &before {
            before.copy_to(&live, &staging.join("before"), target)?;
        }
        validate_editor(source, target, next)?;
        let dest = staging.join("after");
        for file in ["extension.toml", target.editor] {
            copy_managed_file(source, &dest.join(PACKAGE), file).map_err(|e| e.to_string())?;
        }
        if let Some(before) = &before {
            if before.inherit.is_some() {
                copy_managed_file(&live, &dest, INHERIT).map_err(|e| e.to_string())?;
            }
        } else {
            // The first install retains the installers' established default.
            use std::io::Write;
            let mut grant = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(dest.join(INHERIT))
                .map_err(|e| e.to_string())?;
            grant
                .write_all(b"inherit\n")
                .and_then(|()| grant.sync_all())
                .map_err(|e| e.to_string())?;
        }
        validate_editor(&dest.join(PACKAGE), target, next)?;
        Ok(Some(Self {
            before,
            after: Registration::read(&dest, target)?,
        }))
    }

    /// Plan a membership removal: the after state is no registration.
    /// Only the managed official editor is removed; an absent
    /// registration needs no plan, and a user package or alternative
    /// registration is left exactly as it is (it was never the
    /// managed component).
    pub(super) fn stage_removal(
        staging: &Path,
        registry: &Path,
        target: Target,
        current: &str,
    ) -> Result<Option<Self>, String> {
        let live = registry.join(EDITOR);
        match checked_metadata(&live, true) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("cannot inspect the registered editor: {e}")),
        }
        if validate_editor(&live.join(PACKAGE), target, current).is_err() {
            return Ok(None);
        }
        let Some(before) = Registration::read(&live, target)? else {
            return Ok(None);
        };
        before.copy_to(&live, &staging.join("before"), target)?;
        Ok(Some(Self {
            before: Some(before),
            after: None,
        }))
    }

    #[cfg(test)]
    pub(super) fn capture(registry: &Path, id: &str, target: Target) -> Result<Self, String> {
        let work = workspace(registry, id);
        Ok(Self {
            before: Registration::read(&work.join("before"), target)?,
            after: Registration::read(&work.join("after"), target)?,
        })
    }

    pub(super) fn verify(
        &self,
        registry: &Path,
        id: &str,
        target: Target,
        restore: bool,
    ) -> Result<(), String> {
        let work = workspace(registry, id);
        checked_metadata(&work, true).map_err(|e| format!("editor transaction workspace: {e}"))?;
        let (side, expected) = if restore {
            ("before", &self.before)
        } else {
            ("after", &self.after)
        };
        if Registration::read(&work.join(side), target)? != *expected {
            return Err("editor transaction snapshot changed".into());
        }
        Ok(())
    }

    pub(super) fn reconcile(
        &self,
        registry: &Path,
        journal: &Journal,
        target: Target,
        boundary: &impl Fn(&str),
    ) -> Result<(), String> {
        let restore = journal.phase == Phase::Restoring;
        self.verify(registry, &journal.id, target, restore)?;
        let work = workspace(registry, &journal.id);
        let (side, wanted, other) = if restore {
            ("before", self.before.as_ref(), self.after.as_ref())
        } else {
            ("after", self.after.as_ref(), self.before.as_ref())
        };
        let live = registry.join(EDITOR);
        let actual = Registration::read(&live, target)?;
        if actual.as_ref() == wanted {
            return Ok(());
        }
        if actual.as_ref().is_some_and(|entry| Some(entry) != other) {
            return Err("registered editor disagrees with the transaction journal".into());
        }
        let retired = |phase| work.join(format!("retired-{phase}"));
        if actual.is_none() && other.is_some() {
            let apply = Registration::read(&retired("apply"), target)?;
            let restore = Registration::read(&retired("restore"), target)?;
            if ![&apply, &restore].iter().any(|entry| {
                entry
                    .as_ref()
                    .is_some_and(|seal| Some(seal) == wanted || Some(seal) == other)
            }) {
                return Err("registered editor is missing without a recorded displacement".into());
            }
        }
        let pending = if let Some(wanted) = wanted {
            let stage = Staging::new(registry, "publish-editor").map_err(|e| e.to_string())?;
            wanted.copy_to(&work.join(side), stage.path(), target)?;
            Some(stage)
        } else {
            None
        };
        if actual.is_some() {
            let direction = if restore { "restore" } else { "apply" };
            publish_managed(&live, &retired(direction))
                .map_err(|e| format!("cannot move registered editor aside: {e}"))?;
            boundary("editor-moved");
        }
        if let Some(stage) = pending {
            stage
                .publish(&live)
                .map_err(|e| format!("cannot publish registered editor: {e}"))?;
            boundary("editor-published");
        }
        Ok(())
    }
}

/// Remove the editor directory displaced during reconciliation once the
/// transaction is durable. That directory is a byte copy of a registration
/// that survives elsewhere — `before` lives on in the retained transaction
/// workspace (the verified rollback source) and `after` is the live
/// registration — so keeping it makes the editor triplicated in steady
/// state. A displaced directory matching neither recorded side is not
/// provably redundant and is left alone. A deletion failure (a
/// still-mapped editor image on Windows) is deferred to the next
/// transaction's pruning of this workspace, never fatal, and never
/// touches the retained `before` snapshot rollback depends on.
pub(super) fn remove_redundant_retired(registry: &Path, journal: &Journal, target: Target) {
    let Some(plan) = &journal.editor else {
        return;
    };
    let work = workspace(registry, &journal.id);
    for direction in ["apply", "restore"] {
        let path = work.join(format!("retired-{direction}"));
        match checked_metadata(&path, true) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => {
                eprintln!("gev: displaced editor cleanup deferred: {e}");
                continue;
            }
        }
        let redundant = Registration::read(&path, target)
            .ok()
            .flatten()
            .is_some_and(|seal| {
                Some(&seal) == plan.before.as_ref() || Some(&seal) == plan.after.as_ref()
            });
        if !redundant {
            eprintln!(
                "gev: displaced editor at {} does not match the transaction record; leaving it in place",
                path.display()
            );
            continue;
        }
        if let Err(e) = fs::remove_dir_all(&path) {
            eprintln!("gev: displaced editor cleanup deferred: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::transaction::Phase;
    use crate::update::Channel;

    fn write_registration(path: &Path, text: &str, target: Target) {
        fs::create_dir_all(path.join(PACKAGE)).unwrap();
        fs::write(path.join(MANIFEST), format!("{text} manifest")).unwrap();
        fs::write(path.join(PACKAGE).join(target.editor), text).unwrap();
    }

    fn fixture(retired_text: &str) -> (Staging, PathBuf, Journal) {
        // Staging names carry the process id and a wall-clock nonce;
        // parallel tests in one process can land in the same clock
        // tick and collide (Windows ERROR_ALREADY_EXISTS), so each
        // fixture instance takes a unique operation name.
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let operation = format!(
            "editor-retired-test-{}",
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let home = Staging::new(&temp, &operation).unwrap();
        let registry = home.path().join("extensions");
        fs::create_dir(&registry).unwrap();
        let target = Target::for_installation().unwrap();
        let id = "cd".repeat(16);
        let work = workspace(&registry, &id);
        write_registration(&work.join("before"), "old editor", target);
        write_registration(&work.join("after"), "new editor", target);
        write_registration(&work.join("retired-apply"), retired_text, target);
        let plan = EditorPlan::capture(&registry, &id, target).unwrap();
        let journal = Journal {
            schema: 1,
            id,
            phase: Phase::Committed,
            channel: Channel::Stable,
            target: target.triple.into(),
            config_root: home.path().join(".config/gev"),
            before_version: Some("0.1.0".into()),
            after_version: "0.1.1".into(),
            registry_change: true,
            production: true,
            previous: None,
            images: None,
            editor: Some(plan),
        };
        (home, registry, journal)
    }

    #[test]
    fn displaced_copy_of_the_retained_editor_is_removed_before_is_kept() {
        let (_home, registry, journal) = fixture("old editor");
        let target = Target::for_installation().unwrap();
        let work = workspace(&registry, &journal.id);
        remove_redundant_retired(&registry, &journal, target);
        assert!(!work.join("retired-apply").exists());
        // The retained previous-generation backup is the rollback source.
        assert_eq!(
            fs::read(work.join("before/package").join(target.editor)).unwrap(),
            b"old editor"
        );
    }

    #[test]
    fn displaced_editor_matching_neither_side_is_left_alone() {
        let (_home, registry, journal) = fixture("mystery editor");
        let target = Target::for_installation().unwrap();
        let work = workspace(&registry, &journal.id);
        remove_redundant_retired(&registry, &journal, target);
        assert_eq!(
            fs::read(work.join("retired-apply/package").join(target.editor)).unwrap(),
            b"mystery editor"
        );
    }
}
