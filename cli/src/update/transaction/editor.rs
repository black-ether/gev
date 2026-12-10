//! Managed editor snapshots on the registry filesystem.

use super::{Journal, Phase};
use crate::extensions::{
    checked_metadata, copy_managed_file, open_managed_file, publish_managed, Staging,
};
use crate::update::{archive::MAX_EXECUTABLE, read_limited, seal::FileSeal, Target, MAX_METADATA};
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
        let read = |relative, max| {
            FileSeal::read(path, relative, max)
                .map_err(|e| format!("cannot verify editor registration {relative}: {e}"))
        };
        Ok(Some(Self {
            manifest: read(MANIFEST, MAX_METADATA)?,
            executable: read(&format!("{PACKAGE}/{}", target.editor), MAX_EXECUTABLE)?,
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

impl EditorPlan {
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
