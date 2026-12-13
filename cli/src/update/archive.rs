//! Parse a verified release bundle and create only schema-defined files.

use super::{parse_toml, read_limited, Channel, Target, MAX_METADATA};
use crate::extensions::{check_native_executable, valid_component, Manifest, EXTENSION_CONTRACT};
use semver::Version;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::Path;

pub(super) const EDITOR_DIR: &str = "extensions/gev-editor";
const MAX_MEMBERS: usize = 128;
const MAX_EXPANDED: u64 = 512 * 1024 * 1024;
/// Per-executable staging cap. Raised 128 -> 256 MiB
/// in PG3 G7: the async transport's debug/test images
/// (which the update tests seal and stage as fixtures,
/// and which a debug build's self-update would seal)
/// exceed 128 MiB with debug info, while release
/// images remain far below either bound. The archive
/// as a whole stays bounded by MAX_EXPANDED and
/// MAX_ARCHIVE_BYTES.
pub(super) const MAX_EXECUTABLE: u64 = 256 * 1024 * 1024;
const MAX_NOTICES: u64 = 16 * 1024 * 1024;

struct Bundle<'a> {
    root: &'a Path,
    required: Vec<(String, u32, u64)>,
    seen: BTreeSet<String>,
    expanded: u64,
    license_count: usize,
}

impl<'a> Bundle<'a> {
    /// The member schema of one release archive kind (A9.3b): every
    /// kind carries the release metadata and the license set; the
    /// payload members are exactly the component's own files.
    fn new(root: &'a Path, target: Target, kind: &str) -> Self {
        let mut required = vec![
            ("release.toml".into(), 0o644, MAX_METADATA),
            ("LICENSE-APACHE".into(), 0o644, MAX_NOTICES),
            ("THIRD-PARTY-NOTICES".into(), 0o644, MAX_NOTICES),
            ("RUST-STDLIB-COPYRIGHT.html".into(), 0o644, MAX_NOTICES),
        ];
        let editor_members = [
            (format!("{EDITOR_DIR}/extension.toml"), 0o644, MAX_METADATA),
            (
                format!("{EDITOR_DIR}/{}", target.editor),
                0o755,
                MAX_EXECUTABLE,
            ),
        ];
        match kind {
            "bundle" => {
                required.extend(editor_members);
                required.push((format!("bin/{}", target.core), 0o755, MAX_EXECUTABLE));
                required.push((
                    format!("bin/{}", target.companion),
                    0o755,
                    MAX_EXECUTABLE,
                ));
                required.push((target.installer.into(), 0o755, MAX_METADATA));
            }
            "gev" => {
                required.push((format!("bin/{}", target.core), 0o755, MAX_EXECUTABLE));
                required.push((target.installer.into(), 0o755, MAX_METADATA));
            }
            "rrg" => {
                required.push((
                    format!("bin/{}", target.companion),
                    0o755,
                    MAX_EXECUTABLE,
                ));
            }
            "gev-editor" => {
                required.extend(editor_members);
            }
            _ => {}
        }
        Self {
            root,
            required,
            seen: BTreeSet::new(),
            expanded: 0,
            license_count: 0,
        }
    }

    fn file(&mut self, name: &[u8], mode: u32, size: u64, input: impl Read) -> io::Result<()> {
        let name =
            std::str::from_utf8(name).map_err(|_| invalid("non-UTF-8 bundle member name"))?;
        let (expected_mode, limit) = if let Some((_, mode, limit)) =
            self.required.iter().find(|(path, _, _)| path == name)
        {
            (*mode, *limit)
        } else if name
            .strip_prefix("licenses/")
            .is_some_and(|text| valid_component(text) && text.ends_with(".txt"))
        {
            self.license_count += 1;
            (0o644, MAX_NOTICES)
        } else {
            return Err(invalid(format!(
                "unexpected or unsafe bundle member {name:?}"
            )));
        };
        if self.seen.len() >= MAX_MEMBERS || !self.seen.insert(name.to_ascii_lowercase()) {
            return Err(invalid(format!(
                "too many or duplicate bundle members at {name:?}"
            )));
        }
        if mode != expected_mode || size == 0 || size > limit || size > MAX_EXPANDED - self.expanded
        {
            return Err(invalid(format!(
                "invalid mode or size for bundle member {name:?}"
            )));
        }
        self.expanded += size;
        // Relative paths are exact schema paths or a single validated license
        // filename. The root is a fresh private directory. Never unpack links,
        // directories, or attributes using archive-library extraction APIs.
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().expect("bundle member has a parent"))?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        if io::copy(&mut input.take(size + 1), &mut output)? != size {
            return Err(invalid(format!(
                "bundle member length mismatch at {name:?}"
            )));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            output.set_permissions(fs::Permissions::from_mode(expected_mode))?;
        }
        Ok(())
    }

    fn complete(self) -> io::Result<()> {
        for (name, _, _) in self.required {
            if !self.seen.contains(&name.to_ascii_lowercase()) {
                return Err(invalid(format!("bundle is missing {name}")));
            }
        }
        if self.license_count == 0 {
            return Err(invalid("bundle is missing Rust library licenses"));
        }
        Ok(())
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub(super) fn extract(input: File, root: &Path, target: Target, kind: &str) -> io::Result<()> {
    let mut bundle = Bundle::new(root, target, kind);
    extract_members(input, &mut bundle)?;
    bundle.complete()
}

#[cfg(unix)]
fn extract_members(input: File, bundle: &mut Bundle<'_>) -> io::Result<()> {
    use flate2::bufread::GzDecoder;
    use std::io::{BufRead, BufReader};

    let gzip = GzDecoder::new(BufReader::new(input));
    let mut archive = tar::Archive::new(gzip);
    for entry in archive.entries()?.raw(true) {
        let mut entry = entry?;
        let header = entry.header();
        if !header.entry_type().is_file()
            || header.as_ustar().is_none()
            || header.link_name_bytes().is_some()
        {
            return Err(invalid("bundle TAR must contain plain USTAR regular files"));
        }
        let name = header.path_bytes().into_owned();
        bundle.file(&name, header.mode()?, header.size()?, &mut entry)?;
    }
    // Consume the remaining TAR terminator/padding and force gzip CRC/EOF
    // validation. Python's tarfile pads the accepted bundle to a 10 KiB record.
    let mut gzip = archive.into_inner();
    let tail = read_limited(&mut gzip, 10 * 1024, "TAR padding").map_err(invalid)?;
    if tail.len() < 512
        || !tail.iter().all(|byte| *byte == 0)
        || !gzip.into_inner().fill_buf()?.is_empty()
    {
        return Err(invalid("invalid TAR terminator or trailing data"));
    }
    Ok(())
}

#[cfg(windows)]
fn extract_members(input: File, bundle: &mut Bundle<'_>) -> io::Result<()> {
    use flate2::read::DeflateDecoder;
    use rawzip::{CompressionMethod, ZipArchive, RECOMMENDED_BUFFER_SIZE};

    let len = input.metadata()?.len();
    let mut buffer = vec![0; RECOMMENDED_BUFFER_SIZE];
    let map_error = |error: rawzip::Error| invalid(format!("invalid ZIP: {error}"));
    let archive = ZipArchive::from_file(input, &mut buffer).map_err(map_error)?;
    if archive.end_offset() != len || archive.entries_hint() > MAX_MEMBERS as u64 {
        return Err(invalid("invalid ZIP archive length or member count"));
    }
    let mut entries = archive.entries(&mut buffer);
    let mut local_buffer = vec![0; RECOMMENDED_BUFFER_SIZE];
    let mut ranges = Vec::new();
    while let Some(entry) = entries.next_entry().map_err(map_error)? {
        let path = entry.file_path();
        let name = path.as_ref();
        let mode = entry.external_attributes() >> 16;
        if entry.version_made_by().creator_system() != rawzip::CreatorSystem::UNIX
            || mode & 0o170000 != 0o100000
            || entry.is_dir()
            || entry.flags().is_encrypted()
        {
            return Err(invalid("bundle ZIP must contain unencrypted regular files"));
        }
        let payload = archive.get_entry(entry.wayfinder()).map_err(map_error)?;
        let local = payload.local_header(&mut local_buffer).map_err(map_error)?;
        let (start_data, end) = payload.compressed_data_range();
        let start = entry.local_header_offset();
        if local.file_path().as_ref() != name
            || local.flags() != entry.flags()
            || local.compression_method() != entry.compression_method()
            || start >= start_data
            || end > archive.directory_offset()
            || ranges
                .iter()
                .any(|&(previous_start, previous_end)| start < previous_end && previous_start < end)
        {
            return Err(invalid("inconsistent or overlapping ZIP members"));
        }
        ranges.push((start, end));
        let mode = mode & 0o7777;
        let size = entry.uncompressed_size_hint();
        match entry.compression_method() {
            CompressionMethod::DEFLATE => bundle.file(
                name,
                mode,
                size,
                payload.verifying_reader(DeflateDecoder::new(payload.reader())),
            )?,
            CompressionMethod::STORE => {
                bundle.file(name, mode, size, payload.verifying_reader(payload.reader()))?
            }
            _ => return Err(invalid("unsupported ZIP compression method")),
        }
    }
    if ranges.len() as u64 != archive.entries_hint() {
        return Err(invalid("ZIP member count mismatch"));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    schema: u32,
    kind: String,
    version: String,
    channel: Channel,
    target: String,
    revision: String,
    extension_contract: i64,
    compatibility: Compatibility,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Compatibility {
    gev: String,
    gev_editor: String,
    rrg: String,
}

/// Validate a release.toml against the selected release identity
/// and return its pinned revision, so a multi-archive selection
/// can require every part to share one release.
fn check_metadata(
    root: &Path,
    target: Target,
    channel: Channel,
    version: &Version,
    kind: &str,
) -> Result<String, String> {
    let release: Metadata = read_meta(&root.join("release.toml"), "release.toml")?;
    let version = version.to_string();
    if release.schema != 1
        || release.kind != kind
        || release.version != version
        || release.channel != channel
        || release.target != target.triple
        || release.extension_contract != EXTENSION_CONTRACT
        || release.revision.len() != 40
        || !release
            .revision
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
        || [
            &release.compatibility.gev,
            &release.compatibility.gev_editor,
            &release.compatibility.rrg,
        ]
        .into_iter()
        .any(|component| *component != version)
    {
        return Err(
            "release.toml is incompatible with the selected release, channel, or target".into(),
        );
    }
    Ok(release.revision)
}

pub(super) fn validate(
    root: &Path,
    target: Target,
    channel: Channel,
    version: &Version,
) -> Result<(), String> {
    check_metadata(root, target, channel, version, "bundle")?;
    let version = version.to_string();
    validate_editor(&root.join(EDITOR_DIR), target, &version)?;
    for path in [
        root.join("bin").join(target.core),
        root.join("bin").join(target.companion),
    ] {
        validate_native(&path)?;
    }
    Ok(())
}

/// Validate one extracted component archive: its own release.toml
/// (kind included) and its own payload. Returns the archive's
/// pinned revision for the one-release-identity cross-check.
pub(super) fn validate_component(
    root: &Path,
    target: Target,
    channel: Channel,
    version: &Version,
    kind: &str,
) -> Result<String, String> {
    let revision = check_metadata(root, target, channel, version, kind)?;
    let version = version.to_string();
    match kind {
        "gev" => validate_native(&root.join("bin").join(target.core)),
        "rrg" => validate_native(&root.join("bin").join(target.companion)),
        "gev-editor" => validate_editor(&root.join(EDITOR_DIR), target, &version),
        _ => Err(format!("unknown release component {kind}")),
    }?;
    Ok(revision)
}

/// Validate the assembled component layout before it reaches the
/// transaction: exactly the installed set's payloads, each native.
pub(super) fn validate_merged(
    root: &Path,
    target: Target,
    version: &Version,
    companion: bool,
    editor: bool,
) -> Result<(), String> {
    validate_native(&root.join("bin").join(target.core))?;
    if companion {
        validate_native(&root.join("bin").join(target.companion))?;
    }
    if editor {
        validate_editor(&root.join(EDITOR_DIR), target, &version.to_string())?;
    }
    Ok(())
}

pub(super) fn validate_editor(editor: &Path, target: Target, version: &str) -> Result<(), String> {
    let manifest = Manifest::parse(read_meta(
        &editor.join("extension.toml"),
        "editor extension.toml",
    )?)?;
    if manifest.id != "gev-editor"
        || manifest.version != version
        || manifest.contract != EXTENSION_CONTRACT
        || manifest.executables.len() != 1
        || manifest
            .executables
            .get(target.triple)
            .is_none_or(|exe| exe != target.editor)
        || !manifest.resources.is_empty()
        || manifest
            .commands
            .get("open")
            .is_none_or(|args| !args.is_empty())
        || manifest
            .commands
            .get("new")
            .is_none_or(|args| args != &["new"])
    {
        return Err("editor extension.toml is incompatible with the selected release".into());
    }

    validate_native(&editor.join(target.editor))
}

pub(super) fn validate_native(path: &Path) -> Result<(), String> {
    check_native_executable(path)
        .and_then(|()| check_machine(path))
        .map_err(|e| format!("invalid staged executable {}: {e}", path.display()))
}

fn read_meta<T: serde::de::DeserializeOwned>(path: &Path, label: &str) -> Result<T, String> {
    let mut file = File::open(path).map_err(|e| format!("cannot open {label}: {e}"))?;
    parse_toml(&read_limited(&mut file, MAX_METADATA, label)?, label)
}

#[cfg(target_os = "macos")]
fn check_machine(_path: &Path) -> io::Result<()> {
    // The shared Mach-O preflight already verifies the executable CPU type.
    Ok(())
}

#[cfg(target_os = "linux")]
fn check_machine(path: &Path) -> io::Result<()> {
    let mut header = [0; 64];
    File::open(path)?.read_exact(&mut header)?;
    let machine = if cfg!(target_arch = "aarch64") {
        183
    } else {
        62
    };
    if header[4..7] != [2, 1, 1]
        || !matches!(header[16..18], [2 | 3, 0])
        || header[18..20] != [machine, 0]
    {
        return Err(invalid(
            "expected a 64-bit ELF executable for this architecture",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn fixture(names: &[&str], mode: u32) -> Vec<u8> {
        use std::io::Write;

        let mut archive = rawzip::ZipArchiveWriter::new(Vec::new());
        for name in names {
            let (mut entry, config) = archive
                .new_file(name)
                .unix_permissions(mode)
                .start()
                .unwrap();
            let mut writer = config.wrap(&mut entry);
            writer.write_all(b"x").unwrap();
            let (_, descriptor) = writer.finish().unwrap();
            entry.finish(descriptor).unwrap();
        }
        archive.finish().unwrap()
    }

    #[cfg(unix)]
    fn fixture(names: &[&str], mode: u32) -> Vec<u8> {
        let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut archive = tar::Builder::new(gzip);
        for name in names {
            let mut header = tar::Header::new_ustar();
            header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
            if mode & 0o170000 == 0o120000 {
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_link_name("not-staged").unwrap();
                header.set_size(0);
            } else {
                header.set_entry_type(tar::EntryType::Regular);
                header.set_size(1);
            }
            header.set_mode(mode & 0o7777);
            header.set_cksum();
            if mode & 0o170000 == 0o120000 {
                archive.append(&header, io::empty()).unwrap();
            } else {
                archive.append(&header, b"x".as_slice()).unwrap();
            }
        }
        archive.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn native_archive_rejects_unsafe_paths_links_and_duplicates() {
        use crate::extensions::Staging;

        let temp = std::env::temp_dir().canonicalize().unwrap();
        let target = Target::native().unwrap();
        for (names, mode, message) in [
            (&["../outside"][..], 0o100644, "unsafe"),
            (&["/absolute"][..], 0o100644, "unsafe"),
            (&["licenses/C:\\outside.txt"][..], 0o100644, "unsafe"),
            (&["licenses/NUL.txt"][..], 0o100644, "unsafe"),
            (
                &["licenses/One.txt", "licenses/one.txt"][..],
                0o100644,
                "duplicate",
            ),
            (&["release.toml", "release.toml"][..], 0o100644, "duplicate"),
            (&["release.toml"][..], 0o120644, "regular files"),
            (&["release.toml"][..], 0o104644, "mode"),
        ] {
            let scratch = Staging::new(&temp, "invalid-bundle").unwrap();
            let stage = scratch.path().join("bundle");
            fs::create_dir(&stage).unwrap();
            let input = scratch.path().join("archive");
            fs::write(&input, fixture(names, mode)).unwrap();
            let error = extract(File::open(input).unwrap(), &stage, target, "bundle").unwrap_err();
            assert!(error.to_string().contains(message), "{names:?}: {error}");
            assert!(!scratch.path().join("outside").exists());
        }
    }
}

#[cfg(windows)]
fn check_machine(path: &Path) -> io::Result<()> {
    use std::io::{Seek, SeekFrom};

    let mut file = File::open(path)?;
    let mut dos = [0; 64];
    file.read_exact(&mut dos)?;
    let offset = u32::from_le_bytes(dos[60..64].try_into().unwrap());
    file.seek(SeekFrom::Start(u64::from(offset)))?;
    let mut pe = [0; 26];
    file.read_exact(&mut pe)?;
    let flags = u16::from_le_bytes(pe[22..24].try_into().unwrap());
    if pe[..6] != *b"PE\0\0\x64\x86" || pe[24..26] != [0x0b, 0x02] || flags & 0x2002 != 2 {
        return Err(invalid("expected a 64-bit x86 PE executable"));
    }
    Ok(())
}
