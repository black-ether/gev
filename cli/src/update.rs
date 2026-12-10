//! Read-only update preparation for explicitly gev-managed installs.

mod archive;
mod release;
mod seal;
#[cfg(test)]
mod tests;
pub(crate) mod transaction;

use crate::extensions::{checked_metadata, open_managed_file, registry_path, Staging};
use ring::digest::{Context, SHA256};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use transaction::InstallLock;

const MANIFEST: &str = "gev-install.toml";
const MAX_METADATA: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Channel {
    Stable,
    Dev,
}

impl Channel {
    fn config_name(self) -> &'static str {
        match self {
            Self::Stable => "gev",
            Self::Dev => "gev-dev",
        }
    }
}

fn version_channel(version: &Version) -> Option<Channel> {
    if !version.build.is_empty() {
        return None;
    }
    if version.pre.is_empty() {
        return Some(Channel::Stable);
    }
    let ordinal = version.pre.as_str().strip_prefix("dev.")?;
    ordinal
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then_some(Channel::Dev)
}

#[derive(Clone, Copy)]
struct Target {
    triple: &'static str,
    core: &'static str,
    companion: &'static str,
    editor: &'static str,
    installer: &'static str,
    format: &'static str,
}

impl Target {
    fn native() -> Result<Self, String> {
        let target = Self::for_installation()?;
        if target.triple == "aarch64-unknown-linux-gnu" {
            return Err(format!("no release packages for {}", target.triple));
        }
        Ok(target)
    }

    fn for_installation() -> Result<Self, String> {
        let triple = env!("GEV_BUILD_TARGET");
        let (core, companion, editor, installer, format) = match triple {
            "x86_64-pc-windows-msvc" => {
                ("gev.exe", "rrg.exe", "gev-editor.exe", "install.ps1", "zip")
            }
            "x86_64-unknown-linux-gnu" | "aarch64-unknown-linux-gnu" => {
                ("gev", "rrg", "gev-editor", "install.sh", "tar.gz")
            }
            "aarch64-apple-darwin" | "x86_64-apple-darwin" => {
                ("gev", "rrg", "gev-editor-macos", "install.sh", "tar.gz")
            }
            _ => return Err(format!("no release packages for {triple}")),
        };
        Ok(Self {
            triple,
            core,
            companion,
            editor,
            installer,
            format,
        })
    }

    fn archive_name(self, version: &Version) -> String {
        format!("gev-{version}-{}.{}", self.triple, self.format)
    }

    /// The per-component archive for a release.toml kind: `gev`
    /// ships as gev-core-…, the other kinds under their own names.
    fn component_archive_name(self, kind: &str, version: &Version) -> String {
        let stem = if kind == "gev" { "gev-core" } else { kind };
        format!("{stem}-{version}-{}.{}", self.triple, self.format)
    }
}

#[derive(Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
struct InstallManifest {
    channel: Channel,
    version: String,
    target: String,
    config_root: PathBuf,
    files: Vec<String>,
    editor_package: String,
}

impl InstallManifest {
    /// The managed component set (A9.3b): gev is always installed;
    /// rrg is in the set exactly when the manifest lists it, and the
    /// editor is in the set exactly when `editor_package` names the
    /// official package (empty means no managed editor). The set is
    /// encoded in these existing fields only — the manifest format
    /// itself is unchanged from A9.2, so a manifest written by an
    /// earlier release still parses; every pre-A9.3b manifest
    /// describes the full set.
    fn has_companion(&self, target: Target) -> bool {
        self.files.iter().any(|file| file == target.companion)
    }

    fn has_editor(&self) -> bool {
        self.editor_package == "gev-editor"
    }

    fn set_is_valid(&self, target: Target) -> bool {
        (self.files == [target.core] || self.files == [target.core, target.companion])
            && (self.has_editor() || self.editor_package.is_empty())
    }
}

struct ManagedInstall {
    root: PathBuf,
    manifest: InstallManifest,
    target: Target,
    version: Version,
    // Keep this until staging is cleaned up. A9.2b keeps it through apply and
    // acquires the existing registry lock second, for the registry mutation.
    _lock: InstallLock,
}

impl ManagedInstall {
    fn open(exe: &Path, home: &Path, version: &str, target: Target) -> Result<Self, String> {
        let parent = exe
            .parent()
            .ok_or("the running gev has no installation directory")?;
        if !exe.is_absolute() || exe.file_name().is_none_or(|name| name != target.core) {
            return Err(external_install_hint(parent));
        }
        let root = parent
            .canonicalize()
            .map_err(|e| format!("installation path: {e}"))?;
        checked_metadata(&root.join(target.core), false)
            .map_err(|e| format!("running executable: {e}"))?;
        let manifest = install_manifest(&root)?;
        let current = Version::parse(version).map_err(|_| "running gev has an invalid version")?;
        if manifest.version != version
            || manifest.target != target.triple
            || !manifest.set_is_valid(target)
            || version_channel(&current).is_none()
            || (manifest.channel == Channel::Stable && !current.pre.is_empty())
        {
            return Err("gev-install.toml does not match the running managed installation".into());
        }
        let expected = managed_config_root(home, manifest.channel)?;
        if !manifest.config_root.is_absolute()
            || manifest.config_root.canonicalize().ok().as_ref() != Some(&expected)
        {
            return Err("gev-install.toml configuration root does not match its channel".into());
        }
        let lock = InstallLock::acquire(&root)?;
        lock.require_idle()?;
        if install_manifest(&root)? != manifest {
            return Err(
                "managed installation changed while acquiring the update lock; retry".into(),
            );
        }
        // Under the install lock, staging abandoned by a killed update
        // (for example mid-download, before any journal existed) is swept
        // before this invocation stages anything of its own.
        transaction::sweep_install(&root);
        Ok(Self {
            root,
            manifest,
            target,
            version: current,
            _lock: lock,
        })
    }
}

fn managed_config_root(home: &Path, channel: Channel) -> Result<PathBuf, String> {
    let config = home.canonicalize()
        .map_err(|e| format!("home directory: {e}"))?.join(".config");
    let expected = config.join(channel.config_name());
    for dir in [&config, &expected] {
        checked_metadata(dir, true).map_err(|e| format!("managed configuration root: {e}"))?;
    }
    Ok(expected)
}

fn install_manifest(root: &Path) -> Result<InstallManifest, String> {
    let mut file = open_managed_file(root, MANIFEST).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            external_install_hint(root)
        } else {
            format!("cannot open {MANIFEST}: {e}")
        }
    })?;
    parse_toml(&read_limited(&mut file, MAX_METADATA, MANIFEST)?, MANIFEST)
}

fn external_install_hint(root: &Path) -> String {
    let guidance = if root.ends_with(Path::new(".cargo").join("bin")) {
        "refresh this Cargo installation with its original cargo install command"
    } else {
        "use the original package manager or replace a manually placed copy from its distribution source"
    };
    format!("this gev is not a managed installation ({MANIFEST} must identify it); {guidance}")
}

fn parse_toml<T: serde::de::DeserializeOwned>(bytes: &[u8], label: &str) -> Result<T, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| format!("{label} is not UTF-8"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // TOML errors may quote local configuration paths or archive contents.
    toml::from_str(text).map_err(|_| format!("malformed {label}"))
}

fn read_limited(reader: &mut impl Read, limit: u64, label: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {label}: {e}"))?;
    if bytes.len() as u64 > limit {
        return Err(format!("{label} exceeds its size limit"));
    }
    Ok(bytes)
}

fn download_sums(
    client: &release::Client,
    candidate: &release::Candidate,
) -> Result<Vec<u8>, String> {
    let mut sums = client.download(&candidate.sums)?;
    let sums = read_limited(&mut sums, release::MAX_SUMS_BYTES, "SHA256SUMS")?;
    if sums.len() as u64 != candidate.sums.size {
        return Err("SHA256SUMS length disagrees with release metadata".into());
    }
    Ok(sums)
}

fn download_archive(
    client: &release::Client,
    sums: &[u8],
    asset: &release::Asset,
    stage: &Staging,
    name: &str,
) -> Result<File, String> {
    let expected = release::expected_digest(sums, &asset.name)?;
    let mut body = client.download(asset)?.take(asset.size + 1);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(stage.path().join(name))
        .map_err(|e| format!("cannot create private download: {e}"))?;
    let length = io::copy(&mut body, &mut file)
        .map_err(|e| format!("cannot download release archive: {e}"))?;
    if length != asset.size {
        return Err("archive length disagrees with release metadata".into());
    }
    file.rewind()
        .map_err(|e| format!("cannot read private download: {e}"))?;
    let mut sha = Context::new(&SHA256);
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|e| format!("cannot hash release archive: {e}"))?;
        if count == 0 {
            break;
        }
        sha.update(&buffer[..count]);
    }
    if sha.finish().as_ref() != expected {
        return Err("release archive SHA-256 mismatch".into());
    }
    file.rewind()
        .map_err(|e| format!("cannot read verified archive: {e}"))?;
    Ok(file)
}

struct Prepared {
    version: Version,
    stage: Staging,
    bundle_seal: seal::BundleSeal,
    companion: bool,
    editor: bool,
    bundle_mode: bool,
}

impl Prepared {
    fn revalidate(&self, install: &ManagedInstall) -> Result<(), String> {
        let bundle = self.stage.path().join("bundle");
        self.bundle_seal
            .verify(&bundle, install.target, self.companion, self.editor)?;
        if self.bundle_mode {
            archive::validate(
                &bundle,
                install.target,
                install.manifest.channel,
                &self.version,
            )
        } else {
            archive::validate_merged(
                &bundle,
                install.target,
                &self.version,
                self.companion,
                self.editor,
            )
        }
    }
}

/// Whether an update would actually replace a managed editor:
/// the manifest claims the component and the live registration is
/// the managed package for the installed version. When the user
/// has removed the registration or registered an alternative, the
/// transaction stages no editor, so the payload is not downloaded
/// (Hana's B3). An unreadable registry falls back to the manifest
/// claim — the transaction itself surfaces registry errors.
fn editor_will_update(install: &ManagedInstall) -> bool {
    if !install.manifest.has_editor() {
        return false;
    }
    match registry_path(&install.manifest.config_root, false) {
        Ok(registry) => transaction::managed_registered(
            &registry,
            install.target,
            &install.manifest.version,
        ),
        Err(_) => true,
    }
}

fn prepare(install: &ManagedInstall, client: &release::Client) -> Result<Option<Prepared>, String> {
    let channel = install.manifest.channel;
    let target = install.target;
    let companion = install.manifest.has_companion(target);
    let editor = editor_will_update(install);
    // Creating the empty scratch directory proves the install root is writable
    // even when the sidecar already exists. No bundle files are extracted yet.
    let stage = Staging::new(&install.root, "update")
        .map_err(|e| format!("cannot create private update staging: {e}"))?;
    let Some(candidate) = client.select(channel, &install.version, target, companion, editor)?
    else {
        return Ok(None);
    };
    let sums = download_sums(client, &candidate)?;
    let bundle = stage.path().join("bundle");
    fs::create_dir(&bundle).map_err(|e| format!("cannot create bundle staging: {e}"))?;
    let bundle_mode = candidate.parts.len() == 1 && candidate.parts[0].kind == "bundle";
    if bundle_mode {
        let part = &candidate.parts[0];
        let verified = download_archive(client, &sums, &part.asset, &stage, "bundle.download")?;
        archive::extract(verified, &bundle, target, "bundle")
            .map_err(|e| format!("cannot stage release archive: {e}"))?;
        archive::validate(&bundle, target, channel, &candidate.version)?;
    } else {
        // Extract and validate each selected component on its own,
        // then assemble the bundle layout the transaction machinery
        // consumes. Only the installed set's components are present.
        // One release identity is pinned for the whole selection:
        // version, channel and target are checked per archive, and
        // every part must carry the same revision.
        let mut core_release: Option<PathBuf> = None;
        let mut revision: Option<String> = None;
        for part in &candidate.parts {
            let verified = download_archive(
                client,
                &sums,
                &part.asset,
                &stage,
                &format!("{}.download", part.kind),
            )?;
            let dir = stage.path().join(format!("pkg-{}", part.kind));
            fs::create_dir(&dir).map_err(|e| format!("cannot create component staging: {e}"))?;
            archive::extract(verified, &dir, target, part.kind)
                .map_err(|e| format!("cannot stage release archive: {e}"))?;
            let part_revision =
                archive::validate_component(&dir, target, channel, &candidate.version, part.kind)?;
            match &revision {
                None => revision = Some(part_revision),
                Some(expected) if *expected != part_revision => {
                    return Err(
                        "release components do not share one release revision".into(),
                    )
                }
                _ => {}
            }
            assemble_component(&dir, &bundle, part.kind, target)?;
            if part.kind == "gev" {
                core_release = Some(dir.join("release.toml"));
            }
        }
        let core_release = core_release.ok_or("release has no gev component")?;
        fs::copy(&core_release, bundle.join("release.toml"))
            .map_err(|e| format!("cannot assemble release metadata: {e}"))?;
        archive::validate_merged(&bundle, target, &candidate.version, companion, editor)?;
    }
    let bundle_seal = seal::BundleSeal::read(&bundle, target, companion, editor)?;
    Ok(Some(Prepared {
        version: candidate.version,
        stage,
        bundle_seal,
        companion,
        editor,
        bundle_mode,
    }))
}

/// Copy one validated component's payload into the assembled bundle
/// layout: binaries under `bin/`, the editor package under
/// `extensions/gev-editor/`. Metadata and licenses stay in the
/// component directory; the transaction consumes only the payload.
fn assemble_component(
    dir: &Path,
    bundle: &Path,
    kind: &str,
    target: Target,
) -> Result<(), String> {
    let copy = |from: PathBuf, to: PathBuf| -> Result<(), String> {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("cannot assemble component payload: {e}"))?;
        }
        fs::copy(&from, &to).map_err(|e| format!("cannot assemble component payload: {e}"))?;
        Ok(())
    };
    match kind {
        "gev" => copy(
            dir.join("bin").join(target.core),
            bundle.join("bin").join(target.core),
        ),
        "rrg" => copy(
            dir.join("bin").join(target.companion),
            bundle.join("bin").join(target.companion),
        ),
        "gev-editor" => {
            copy(
                dir.join(archive::EDITOR_DIR).join("extension.toml"),
                bundle.join(archive::EDITOR_DIR).join("extension.toml"),
            )?;
            copy(
                dir.join(archive::EDITOR_DIR).join(target.editor),
                bundle.join(archive::EDITOR_DIR).join(target.editor),
            )
        }
        _ => Err(format!("unknown release component {kind}")),
    }
}

fn apply_prepared(install: &ManagedInstall, ready: &Prepared) -> Result<(), String> {
    ready.revalidate(install)?;
    let next = InstallManifest {
        version: ready.version.to_string(),
        channel: install.manifest.channel,
        target: install.manifest.target.clone(),
        config_root: install.manifest.config_root.clone(),
        files: install.manifest.files.clone(),
        editor_package: install.manifest.editor_package.clone(),
    };
    transaction::activate(
        &install._lock,
        &install.manifest,
        &next,
        &ready.stage.path().join("bundle"),
        &ready.bundle_seal,
    )
}

pub(crate) fn run(rollback: bool) -> i32 {
    let result = (|| {
        let exe =
            std::env::current_exe().map_err(|e| format!("cannot locate the running gev: {e}"))?;
        let home = gev_ai::paths::home_dir_with(&|key| std::env::var_os(key))
            .ok_or("cannot resolve the managed installation's home directory")?;
        let target = if rollback { Target::for_installation()? } else { Target::native()? };
        let install = ManagedInstall::open(&exe, &home, crate::VERSION, target)?;
        if rollback {
            let previous = transaction::rollback(&install)?;
            println!("Rolled back gev from {} to {previous}.", install.version);
            return Ok(());
        }
        if let Some(ready) = prepare(&install, &release::Client::new())? {
            apply_prepared(&install, &ready)?;
            println!("Updated gev from {} to {}.", install.version, ready.version);
        } else {
            println!(
                "No newer release for this channel. Installed version is {}.",
                install.version
            );
        }
        Ok::<_, String>(())
    })();
    match result {
        Ok(()) => 0,
        Err(error) => {
            let operation = if rollback { "rollback" } else { "update" };
            eprintln!("gev: {operation}: {error}");
            1
        }
    }
}
