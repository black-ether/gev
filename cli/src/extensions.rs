//! Local executable manifests, user aliases, and process dispatch.

use std::collections::{btree_map::Entry, BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod install;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) use install::{copy_managed_file, open_managed_file, sidecar_lock, Staging};
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) use install::{registry_path, sync_managed_directory, update_registry_lock, RegistryClaim, UpdateRegistryLock};
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) use install::publish_managed;
#[cfg(target_os = "macos")]
mod macho;

const MANIFEST: &str = "extension.toml";
pub(crate) const EXTENSION_CONTRACT: i64 = 1;
const INHERIT_ENV: &str = ".inherit-environment";
const HELP: &str = "Usage: gev ext list\n       gev ext install <directory> [--inherit-env]\n       gev ext run <id> <command> [<arg> ...]\n       gev ext remove <id>\n";

pub(crate) fn run(args: &[OsString]) -> i32 {
    match args {
        [help] if help == "-h" || help == "--help" => {
            print!("{HELP}");
            0
        }
        [verb] if verb == "list" => {
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            return report(list());

            #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
            report(Err(
                "extension listing is supported on Windows, Linux and macOS".into(),
            ))
        }
        [verb, source, options @ ..]
            if verb == "install"
                && !source.is_empty()
                && !source.as_encoded_bytes().starts_with(b"-")
                && (options.is_empty() || matches!(options, [flag] if flag == "--inherit-env")) =>
        {
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            return report(install::run(Path::new(source), !options.is_empty()));

            #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
            report(Err(
                "extension installation is supported on Windows, Linux and macOS".into(),
            ))
        }
        [verb, id, command, tail @ ..] if verb == "run" => {
            let target = id
                .to_str()
                .zip(command.to_str())
                .filter(|(id, command)| valid_id(id) && valid_name(command));
            match target {
                Some((id, command)) => run_registered(id, command, tail),
                None => {
                    eprintln!("gev: invalid extension ID or command name");
                    2
                }
            }
        }
        [verb, id] if verb == "remove" => {
            let Some(id) = id.to_str().filter(|id| valid_id(id)) else {
                eprintln!("gev: invalid extension ID");
                return 2;
            };
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            return report(install::remove(id));

            #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
            {
                let _ = id;
                report(Err(
                    "extension removal is supported on Windows, Linux and macOS".into(),
                ))
            }
        }
        _ => {
            eprint!("{HELP}");
            2
        }
    }
}

/// `None` means this token has no alias record. Once a record exists, every
/// failure belongs to extension dispatch and must stay out of the AI route.
pub(crate) fn run_alias(alias: &str, tail: &[OsString]) -> Option<i32> {
    if !valid_id(alias) {
        return None;
    }
    let root = config_root()?;
    let alias_path = format!("extension-aliases/{alias}.toml");
    let record = root.join(&alias_path);
    match fs::symlink_metadata(&record) {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return None;
        }
        Err(e) => return Some(report(Err(format!("cannot read alias '{alias}': {e}")))),
        Ok(_) => {}
    }
    #[cfg(target_os = "macos")]
    match checked_path(&root, "extension-aliases", true)
        .and_then(|dir| has_exact_name(&dir, &format!("{alias}.toml")))
    {
        Ok(true) => {}
        Ok(false) => return None,
        Err(e) => return Some(report(Err(format!("cannot read alias '{alias}': {e}")))),
    }
    let result = (|| {
        let record = checked_path(&root, &alias_path, false).map_err(|e| e.to_string())?;
        let mut table = read_table(&record)?;
        let id: String = take(&mut table, "id")?;
        let command: String = take(&mut table, "command")?;
        if !table.is_empty() || !valid_id(&id) || !valid_name(&command) {
            return Err("expected a valid extension ID and command".into());
        }
        dispatch_at(&root, &id, &command, tail)
    })();
    Some(report(
        result.map_err(|error| format!("alias '{alias}': {error}")),
    ))
}

fn report(result: Result<i32, String>) -> i32 {
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("gev: {error}");
            1
        }
    }
}

fn config_root() -> Option<PathBuf> {
    gev_ai::paths::config_dir_with(&crate::env_get).filter(|path| path.is_absolute())
}

pub(crate) fn run_registered(id: &str, command: &str, tail: &[OsString]) -> i32 {
    let result = config_root()
        .ok_or_else(|| format!("extension '{id}' requires an absolute gev configuration directory"))
        .and_then(|root| dispatch_at(&root, id, command, tail));
    report(result)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn registration_path(registry: &Path, id: &str) -> Result<PathBuf, String> {
    checked_path(registry, id, true).map_err(|e| registration_error(registry, id, e))
}

// APFS can resolve a lowercase path to an entry that the contract excludes.
// List already gets the exact spelling from its directory enumeration.
#[cfg(target_os = "macos")]
fn require_exact_registration(registry: &Path, id: &str) -> Result<(), String> {
    match has_exact_name(registry, id) {
        Ok(true) => Ok(()),
        Ok(false) => Err(registration_error(
            registry,
            id,
            io::ErrorKind::NotFound.into(),
        )),
        Err(error) => Err(registration_error(registry, id, error)),
    }
}

#[cfg(target_os = "macos")]
fn has_exact_name(dir: &Path, name: &str) -> io::Result<bool> {
    for entry in fs::read_dir(dir)? {
        if entry?.file_name() == name {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn registration_error(registry: &Path, id: &str, error: io::Error) -> String {
    if error.kind() == io::ErrorKind::NotFound {
        let expected = registry.join(id).join("package").join(MANIFEST);
        format!(
            "extension '{id}' is not installed (expected {})",
            expected.display()
        )
    } else {
        format!("cannot access extension '{id}': {error}")
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn resolve_registry(root: &Path, id: &str) -> Result<PathBuf, String> {
    install::registry_path(root, false).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            registration_error(&root.join("extensions"), id, e)
        } else {
            format!("cannot access extension registry: {e}")
        }
    })
}

/// Load and validate the manifest of one registered installation.
/// Shared by dispatch and `list`, so both report the same package.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn load_manifest(
    registry: &Path,
    id: &str,
) -> Result<(PathBuf, PathBuf, Manifest), String> {
    let installation = registration_path(registry, id)?;
    let package = checked_path(&installation, "package", true)
        .map_err(|e| format!("extension '{id}' package is unavailable: {e}"))?;
    let manifest = checked_path(&package, MANIFEST, false)
        .map_err(|e| format!("extension '{id}' manifest is unavailable: {e}"))?;
    let manifest =
        Manifest::read(&manifest, id).map_err(|e| format!("extension '{id}' manifest: {e}"))?;
    Ok((installation, package, manifest))
}

/// Every check dispatch performs before it may spawn: target support,
/// a native executable, every declared resource, and a valid
/// environment-inheritance approval. Returns the canonical executable
/// and whether ambient inheritance was approved. Creates nothing.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn launch_check(
    installation: &Path,
    package: &Path,
    manifest: &Manifest,
    id: &str,
) -> Result<(PathBuf, bool), String> {
    let target = env!("GEV_BUILD_TARGET");
    let executable = manifest
        .executables
        .get(target)
        .ok_or_else(|| format!("extension '{id}' does not support target '{target}'"))?;
    let executable = checked_path(package, executable, false)
        .and_then(|path| path.canonicalize())
        .map_err(|e| format!("extension '{id}' executable is unavailable: {e}"))?;
    check_native_executable(&executable)
        .map_err(|e| format!("extension '{id}' executable is invalid: {e}"))?;
    for resource in &manifest.resources {
        checked_path(package, resource, false)
            .map_err(|e| format!("extension '{id}' resource '{resource}' is unavailable: {e}"))?;
    }
    let inherit = match checked_path(installation, INHERIT_ENV, false) {
        Ok(path) => {
            let approved =
                fs::read(path).map_err(|e| format!("cannot read environment approval: {e}"))?;
            if approved != b"inherit\n" && approved != b"inherit\r\n" {
                return Err(format!("invalid environment approval for extension '{id}'"));
            }
            true
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => {
            return Err(format!(
                "cannot read environment approval for extension '{id}': {e}"
            ))
        }
    };
    Ok((executable, inherit))
}

/// Collapse a diagnostic to one line, so a multi-line cause (a TOML
/// parse error, say) cannot break the one-line-per-entry list shape.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `gev ext list`: every valid-ID registration, in ID order, on
/// stdout. A healthy entry names its package version, contract,
/// commands and launchability; a damaged entry names its diagnostic
/// instead and is not launchable. Broken entries do not fail the
/// listing (exit 0); only a registry that cannot be enumerated at
/// all fails (exit 1, through `report`). An absent registry is an
/// empty list. Listing never creates a data directory, never spawns
/// a child, and holds the registry lock only while enumerating.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn list() -> Result<i32, String> {
    let root =
        config_root().ok_or("extensions require an absolute gev configuration directory")?;
    let registry = match install::registry_path(&root, false) {
        Ok(registry) => registry,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(format!("cannot enumerate extension registry: {e}")),
    };
    let _lock = install::registry_lock(&registry)?;
    let entries = fs::read_dir(&registry)
        .map_err(|e| format!("cannot enumerate extension registry: {e}"))?;
    let mut ids: Vec<String> = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|e| format!("cannot enumerate extension registry: {e}"))?;
        // Only valid IDs name registrations. This excludes the
        // `.registry.lock` sidecar, `.install-…` / `.remove-…`
        // staging directories, and any other foreign entry.
        if let Some(id) = entry.file_name().to_str().filter(|id| valid_id(id)) {
            ids.push(id.to_owned());
        }
    }
    ids.sort();
    for id in &ids {
        match load_manifest(&registry, id) {
            Ok((installation, package, manifest)) => {
                let commands: Vec<_> = manifest.commands.keys().map(String::as_str).collect();
                let head = format!(
                    "{id}  version {}  contract {}  commands: {}",
                    manifest.version,
                    manifest.contract,
                    commands.join(", ")
                );
                match launch_check(&installation, &package, &manifest, id) {
                    Ok(_) => println!("{head}  launchable: yes"),
                    Err(error) => println!("{head}  launchable: no ({})", one_line(&error)),
                }
            }
            Err(error) => println!("{id}  launchable: no ({})", one_line(&error)),
        }
    }
    Ok(0)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn dispatch_at(root: &Path, id: &str, command: &str, tail: &[OsString]) -> Result<i32, String> {
    let registry = resolve_registry(root, id)?;
    let lock = install::registry_lock(&registry)?;
    #[cfg(target_os = "macos")]
    require_exact_registration(&registry, id)?;
    let (installation, package, manifest) = load_manifest(&registry, id)?;
    let prefix = manifest
        .commands
        .get(command)
        .ok_or_else(|| format!("extension '{id}' does not declare command '{command}'"))?;
    let (executable, inherit) = launch_check(&installation, &package, &manifest, id)?;
    let data = data_dir(root, id)
        .map_err(|e| format!("cannot open extension '{id}' data directory: {e}"))?;
    let args: Vec<_> = prefix
        .iter()
        .map(OsString::from)
        .chain(tail.iter().cloned())
        .collect();
    // Spawn contract: argv only, and the child environment is cleared
    // unless `launch_check` approved the registration's inherit-env
    // grant; `spawn` itself adds only `GEV_EXTENSION_DATA_DIR`. An
    // extension therefore sees no host configuration (including no
    // config root) unless the user granted inheritance at install.
    let mut child = spawn(&executable, &args, &data, inherit)
        .map_err(|e| format!("extension '{id}' could not be started: {e}"))?;
    drop(lock);
    let status = child
        .wait()
        .map_err(|e| format!("extension '{id}' could not be waited for: {e}"))?;
    Ok(status
        .code()
        .unwrap_or_else(|| status_without_code(&status)))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn dispatch_at(_root: &Path, _id: &str, _command: &str, _tail: &[OsString]) -> Result<i32, String> {
    Err("extension launch is supported on Windows, Linux and macOS".into())
}

#[cfg(unix)]
fn status_without_code(status: &std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status.signal().map_or(1, |signal| 128 + signal)
}

#[cfg(not(unix))]
fn status_without_code(_status: &std::process::ExitStatus) -> i32 {
    1
}

pub(crate) struct Manifest {
    pub(crate) contract: i64,
    pub(crate) id: String,
    pub(crate) version: String,
    pub(crate) executables: BTreeMap<String, String>,
    pub(crate) commands: BTreeMap<String, Vec<String>>,
    pub(crate) resources: Vec<String>,
}

impl Manifest {
    fn read(path: &Path, id: &str) -> Result<Self, String> {
        let manifest = Self::parse(read_table(path)?)?;
        if manifest.id != id {
            return Err("manifest ID does not match its installation directory".into());
        }
        Ok(manifest)
    }

    pub(crate) fn parse(mut table: toml::Table) -> Result<Self, String> {
        let contract: i64 = take(&mut table, "contract")?;
        if contract != EXTENSION_CONTRACT {
            return Err(format!("unsupported contract version {contract}"));
        }
        let id: String = take(&mut table, "id")?;
        if !valid_id(&id) {
            return Err("invalid manifest ID".into());
        }
        let version: String = take(&mut table, "version")?;
        if version.is_empty()
            || version.len() > 64
            || !version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'_' | b'-'))
        {
            return Err("invalid package version label".into());
        }
        let executables: BTreeMap<String, String> = take(&mut table, "executables")?;
        let commands: BTreeMap<String, Vec<String>> = take(&mut table, "commands")?;
        let resources: Vec<String> = if table.contains_key("resources") {
            take(&mut table, "resources")?
        } else {
            Vec::new()
        };
        if let Some(field) = table.keys().next() {
            return Err(format!("unknown field {field:?}"));
        }
        if executables.is_empty()
            || executables.keys().any(|target| {
                target.is_empty()
                    || !target.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'
                    })
            })
        {
            return Err("expected executable paths keyed by target triple".into());
        }
        if commands.is_empty()
            || commands.iter().any(|(name, prefix)| {
                !valid_name(name) || prefix.iter().any(|arg| arg.contains('\0'))
            })
        {
            return Err("expected valid command names and argument prefixes without NUL".into());
        }
        validate_package_paths(&executables, &resources)?;
        Ok(Self {
            contract,
            id,
            version,
            executables,
            commands,
            resources,
        })
    }
}

fn read_table(path: &Path) -> Result<toml::Table, String> {
    fs::read_to_string(path)
        .map_err(|e| e.to_string())?
        .parse()
        .map_err(|e: toml::de::Error| e.to_string())
}

fn take<T: serde::de::DeserializeOwned>(table: &mut toml::Table, key: &str) -> Result<T, String> {
    table
        .remove(key)
        .ok_or_else(|| format!("missing field '{key}'"))?
        .try_into()
        .map_err(|e| format!("invalid field '{key}': {e}"))
}

fn valid_name(name: &str) -> bool {
    name.len() <= 64
        && name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn valid_id(id: &str) -> bool {
    valid_name(id) && !windows_device(id)
}

fn windows_device(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || matches!(
            stem.as_bytes(),
            [b'c', b'o', b'm', b'0'..=b'9'] | [b'l', b'p', b't', b'0'..=b'9']
        )
}

pub(crate) fn valid_component(component: &str) -> bool {
    component
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && component
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !component.ends_with('.')
        && !windows_device(component)
}

fn validate_package_paths(
    executables: &BTreeMap<String, String>,
    resources: &[String],
) -> Result<(), String> {
    let executables: BTreeSet<_> = executables.values().map(String::as_str).collect();
    let mut entries = BTreeMap::from([(MANIFEST.to_owned(), (MANIFEST, false))]);
    for path in executables
        .into_iter()
        .chain(resources.iter().map(String::as_str))
    {
        if !path.split('/').all(valid_component) {
            return Err(format!("invalid package path {path:?}"));
        }
        let prefixes = path
            .match_indices('/')
            .map(|(index, _)| (&path[..index], true));
        for (name, is_dir) in prefixes.chain([(path, false)]) {
            match entries.entry(name.to_ascii_lowercase()) {
                Entry::Vacant(entry) => {
                    entry.insert((name, is_dir));
                }
                Entry::Occupied(entry) if is_dir && *entry.get() == (name, true) => {}
                Entry::Occupied(_) => return Err(format!("conflicting package path {path:?}")),
            }
        }
    }
    Ok(())
}

pub(crate) fn checked_metadata(path: &Path, directory: bool) -> io::Result<Metadata> {
    let meta = fs::symlink_metadata(path)?;
    check_file_type(path, &meta, directory)?;
    Ok(meta)
}

fn check_file_type(path: &Path, meta: &Metadata, directory: bool) -> io::Result<()> {
    let expected_type = if directory {
        meta.is_dir()
    } else {
        meta.is_file()
    };
    if meta.file_type().is_symlink() || is_reparse_point(meta) || !expected_type {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsafe or unexpected file type at {}", path.display()),
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn is_reparse_point(meta: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_meta: &Metadata) -> bool {
    false
}

/// The root is the account's config directory or a package already checked
/// under it. Inspect every managed component before using the next one.
fn checked_path(root: &Path, relative: &str, directory: bool) -> io::Result<PathBuf> {
    checked_metadata(root, true)?;
    let mut path = root.to_owned();
    let mut components = relative.split('/').peekable();
    while let Some(component) = components.next() {
        path.push(component);
        checked_metadata(&path, directory || components.peek().is_some())?;
    }
    Ok(path)
}

fn data_dir(root: &Path, id: &str) -> io::Result<PathBuf> {
    let parent = root.join("extension-data");
    let data = parent.join(id);
    for dir in [&parent, &data] {
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = fs::DirBuilder::new();
            builder.mode(0o700);
            builder
        };
        #[cfg(not(unix))]
        let builder = fs::DirBuilder::new();
        match builder.create(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        checked_metadata(dir, true)?;
    }
    data.canonicalize()
}

pub(crate) fn check_native_executable(path: &Path) -> io::Result<()> {
    let mut file = File::open(path)?;
    let mut header = [0; 4];
    file.read_exact(&mut header)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file.metadata()?.permissions().mode() & 0o111 == 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "file has no execute permission",
            ));
        }
    }
    #[cfg(not(target_os = "macos"))]
    let native = if cfg!(windows) {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            && header.starts_with(b"MZ")
    } else {
        header == *b"\x7fELF"
    };
    #[cfg(target_os = "macos")]
    let native = macho::is_executable(&file, header)?;
    if !native {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a native executable",
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn spawn(
    executable: &Path,
    args: &[OsString],
    data: &Path,
    inherit: bool,
) -> io::Result<gev_ai::launch::Child> {
    use gev_ai::launch::{launch, Console, Environment, LaunchSpec, Stdio};

    let mut env: Vec<(OsString, OsString)> = if inherit {
        std::env::vars_os().collect()
    } else {
        Vec::new()
    };
    // Match Command::env's Windows case-insensitive replacement: the data
    // directory is always managed, never taken from the ambient environment.
    env.retain(|(name, _)| !extension_env_name_matches(name));
    env.push((
        OsString::from("GEV_EXTENSION_DATA_DIR"),
        data.as_os_str().to_owned(),
    ));
    launch(LaunchSpec {
        program: executable.to_path_buf(),
        args: args.to_vec(),
        env: Environment::Replace(env),
        cwd: None,
        stdin: Stdio::Inherit,
        stdout: Stdio::Inherit,
        stderr: Stdio::Inherit,
        console: Console::Parent,
    })
}

#[cfg(windows)]
fn extension_env_name_matches(name: &OsString) -> bool {
    use std::os::windows::ffi::OsStrExt;

    let ascii_lower = |unit: u16| {
        if (b'A' as u16..=b'Z' as u16).contains(&unit) {
            unit + (b'a' - b'A') as u16
        } else {
            unit
        }
    };
    let mut actual = name.encode_wide();
    let mut expected = "GEV_EXTENSION_DATA_DIR".encode_utf16();
    loop {
        match (actual.next(), expected.next()) {
            (Some(a), Some(b)) if ascii_lower(a) == ascii_lower(b) => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn spawn(
    executable: &Path,
    args: &[OsString],
    data: &Path,
    inherit: bool,
) -> io::Result<UnixChild> {
    use std::ffi::{c_char, CString};
    use std::os::unix::ffi::OsStrExt;

    let executable = CString::new(executable.as_os_str().as_bytes())?;
    let args: Vec<_> = std::iter::once(Ok(executable.clone()))
        .chain(args.iter().map(|arg| CString::new(arg.as_bytes())))
        .collect::<Result<_, _>>()?;
    let mut vars = if inherit {
        std::env::vars_os().collect()
    } else {
        BTreeMap::new()
    };
    vars.insert(
        OsString::from("GEV_EXTENSION_DATA_DIR"),
        data.as_os_str().to_owned(),
    );
    let env: Vec<_> = vars
        .into_iter()
        .map(|(mut name, value)| {
            name.push("=");
            name.push(value);
            CString::new(name.as_bytes())
        })
        .collect::<Result<_, _>>()?;
    let pointers = |strings: &[CString]| -> Vec<*mut c_char> {
        strings
            .iter()
            .map(|s| s.as_ptr().cast_mut())
            .chain([std::ptr::null_mut()])
            .collect()
    };
    let argv = pointers(&args);
    let envp = pointers(&env);
    let mut pid = 0;
    // SE2-H3b-M (macOS): take the shared host launch gate around
    // the spawn only, so this spawn cannot capture another
    // participant's not-yet-CLOEXEC descriptors and the executor
    // cannot capture this child's. The guard drops at the end of
    // this function — the wait lives in UnixChild::wait, outside
    // the gate. Linux needs no gate (atomic CLOEXEC creation).
    #[cfg(target_os = "macos")]
    let _launch_gate = gev_ai::spawn_gate::acquire();
    // The path, argv and envp are NUL-terminated and live throughout spawn.
    // Inherited descriptors and cwd need no file actions. Unlike execvp,
    // posix_spawn by path returns ENOEXEC without invoking a shell.
    let error = unsafe {
        libc::posix_spawn(
            &mut pid,
            executable.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            argv.as_ptr(),
            envp.as_ptr(),
        )
    };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error));
    }
    Ok(UnixChild(pid))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
struct UnixChild(libc::pid_t);

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl UnixChild {
    fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        use std::os::unix::process::ExitStatusExt;
        let mut status = 0;
        loop {
            // Spawn supplied a child PID and status is writable.
            if unsafe { libc::waitpid(self.0, &mut status, 0) } == self.0 {
                return Ok(std::process::ExitStatus::from_raw(status));
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}
