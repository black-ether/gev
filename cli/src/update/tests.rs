use super::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::Duration;

struct Home {
    scratch: Staging,
}

impl Home {
    fn new() -> Self {
        let temp = std::env::temp_dir().canonicalize().unwrap();
        Self {
            scratch: Staging::new(&temp, "update-test").unwrap(),
        }
    }

    fn root(&self) -> &Path {
        self.scratch.path()
    }

    fn install(&self, target: Target, channel: Channel, version: &str) -> PathBuf {
        let name = channel.config_name();
        let install = self.root().join(name);
        let config = self.root().join(".config").join(name);
        fs::create_dir(&install).unwrap();
        fs::create_dir_all(config.join("extensions/third-party")).unwrap();
        fs::create_dir_all(config.join("extension-data/gev-editor")).unwrap();
        fs::write(config.join("ai.toml"), "provider configuration marker").unwrap();
        fs::write(config.join("gevcard.toml"), "credential marker").unwrap();
        fs::write(
            config.join("extensions/third-party/keep"),
            "extension marker",
        )
        .unwrap();
        fs::write(
            config.join("extension-data/gev-editor/keep"),
            "editor data marker",
        )
        .unwrap();
        fs::write(install.join(target.core), b"current gev").unwrap();
        fs::write(install.join(target.companion), b"current rrg").unwrap();
        let mut manifest = toml::Table::new();
        let channel = if channel == Channel::Stable {
            "stable"
        } else {
            "dev"
        };
        for (key, value) in [
            ("channel", channel),
            ("version", version),
            ("target", target.triple),
            ("editor_package", "gev-editor"),
            ("config_root", config.to_str().unwrap()),
        ] {
            manifest.insert(key.into(), toml::Value::String(value.into()));
        }
        manifest.insert(
            "files".into(),
            toml::Value::Array(
                [target.core, target.companion]
                    .into_iter()
                    .map(|name| name.into())
                    .collect(),
            ),
        );
        // PowerShell 5.1 writes UTF-8 with BOM.
        fs::write(install.join(MANIFEST), format!("\u{feff}{manifest}")).unwrap();
        install.join(target.core)
    }
}

struct Reply {
    status: &'static str,
    location: Option<&'static str>,
    bytes: Vec<u8>,
}

impl Reply {
    fn ok(bytes: Vec<u8>) -> Self {
        Self {
            status: "200 OK",
            location: None,
            bytes,
        }
    }
}

struct Server {
    origin: String,
    join: Option<JoinHandle<(Vec<String>, usize)>>,
}

impl Server {
    fn start(routes: impl FnOnce(&str) -> BTreeMap<String, Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let routes = routes(&origin);
        let join = thread::spawn(move || {
            let mut requests = Vec::new();
            let mut dropped = 0;
            loop {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut request = String::new();
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => {
                            dropped += 1;
                            request.clear();
                            break;
                        }
                        Ok(_) if line == "\r\n" => break,
                        Ok(_) => request.push_str(&line),
                    }
                }
                if request.is_empty() {
                    continue;
                }
                let path = request.split_whitespace().nth(1).unwrap();
                if path == "/stop" {
                    return (requests, dropped);
                }
                let missing = Reply {
                    status: "404 Not Found",
                    location: None,
                    bytes: Vec::new(),
                };
                let reply = routes.get(path).unwrap_or(&missing);
                write!(
                    socket,
                    "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    reply.status,
                    reply.bytes.len()
                )
                .unwrap();
                if let Some(location) = reply.location {
                    write!(socket, "Location: {location}\r\n").unwrap();
                }
                write!(socket, "\r\n").unwrap();
                socket.write_all(&reply.bytes).unwrap();
                requests.push(request);
            }
        });
        Self {
            origin,
            join: Some(join),
        }
    }

    fn client(&self) -> release::Client {
        release::Client::fixture(self.origin.clone())
    }

    fn finish(&mut self) -> Vec<String> {
        let worker = self.join.take().unwrap();
        let mut wake = TcpStream::connect(self.origin.strip_prefix("http://").unwrap()).unwrap();
        wake.write_all(b"GET /stop HTTP/1.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        let (requests, dropped) = worker.join().unwrap();
        assert_eq!(
            dropped, 0,
            "fixture connections dropped before the request was read"
        );
        for request in &requests {
            let lowered = request.to_ascii_lowercase();
            for header in [
                "\nauthorization:",
                "\nproxy-authorization:",
                "\ncookie:",
                "\nx-api-key:",
            ] {
                assert!(
                    !lowered.contains(header),
                    "credential header on release request"
                );
            }
        }
        requests
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if self.join.is_some() && !thread::panicking() {
            self.finish();
        }
    }
}

const LIST: &str = "/repos/black-ether/gev/releases?per_page=100&page=1";
const DOWNLOAD: &str = "/black-ether/gev/releases/download";

#[test]
fn update_route_rejects_extra_arguments_before_reading_stdin() {
    let args = ["--update".into(), "--log".into()];
    assert_eq!(crate::run_invocation(&args, || panic!("read stdin")), 2);
}

fn record(tag: &str, dev: bool, draft: bool, assets: Vec<Value>) -> Value {
    json!({"tag_name": tag, "prerelease": dev, "draft": draft, "assets": assets})
}

fn bundle_routes(
    origin: &str,
    target: Target,
    version: &str,
    channel: Channel,
    bytes: Vec<u8>,
    sums: Vec<u8>,
) -> BTreeMap<String, Reply> {
    let name = target.archive_name(&Version::parse(version).unwrap());
    let stem = format!("{DOWNLOAD}/v{version}");
    let archive_url = format!("{stem}/{name}");
    let sums_url = format!("{stem}/SHA256SUMS");
    let release = record(
        &format!("v{version}"),
        channel == Channel::Dev,
        false,
        vec![
            json!({"name": "SHA256SUMS", "size": sums.len(), "browser_download_url": format!("{origin}{sums_url}")}),
            json!({"name": name, "size": bytes.len(), "browser_download_url": format!("{origin}{archive_url}")}),
        ],
    );
    BTreeMap::from([
        (
            LIST.into(),
            Reply::ok(serde_json::to_vec(&[release]).unwrap()),
        ),
        (sums_url, Reply::ok(sums)),
        (archive_url, Reply::ok(bytes)),
    ])
}

#[test]
fn eligibility_binds_running_location_channel_and_inventory() {
    let target = Target::native().unwrap();
    let home = Home::new();
    let exe = home.install(target, Channel::Stable, "0.1.0");
    let manifest_path = exe.with_file_name(MANIFEST);
    let marker = fs::read_to_string(&manifest_path).unwrap();
    let managed = ManagedInstall::open(&exe, home.root(), "0.1.0", target).unwrap();
    assert_eq!(managed.manifest.channel, Channel::Stable);
    let second = ManagedInstall::open(&exe, home.root(), "0.1.0", target);
    assert!(second.err().unwrap().contains("lock"));
    drop(managed);
    assert!(ManagedInstall::open(&exe, home.root(), "0.1.0", target).is_ok());
    let dev = home.install(target, Channel::Dev, "0.1.0");
    assert!(ManagedInstall::open(&dev, home.root(), "0.1.0", target).is_ok());

    for bad in [
        marker.replace("0.1.0", "0.2.0"),
        marker.replace(target.triple, "unrelated-target"),
        marker.replace(target.companion, "other"),
        marker.replace("channel = \"stable\"", "channel = \"dev\""),
        format!("{marker}\nunknown = true\n"),
    ] {
        fs::write(&manifest_path, bad).unwrap();
        assert!(ManagedInstall::open(&exe, home.root(), "0.1.0", target).is_err());
    }
    fs::remove_file(&manifest_path).unwrap();
    assert!(ManagedInstall::open(&exe, home.root(), "0.1.0", target)
        .err()
        .unwrap()
        .contains("not a managed installation"));
    let outside_marker = home.root().join("outside.toml");
    fs::write(&outside_marker, marker).unwrap();
    fs::hard_link(outside_marker, &manifest_path).unwrap();
    assert!(ManagedInstall::open(&exe, home.root(), "0.1.0", target)
        .err()
        .unwrap()
        .contains("hard-linked file"));
}

#[test]
fn managed_install_opens_for_every_component_set() {
    let target = Target::native().unwrap();
    let home = Home::new();
    let exe = home.install(target, Channel::Stable, "0.1.0");
    let manifest_path = exe.with_file_name(MANIFEST);
    let full = fs::read_to_string(&manifest_path).unwrap();
    // Every A9.3b set opens: the full set, core + editor, core + rrg,
    // and core only. Membership lives in files/editor_package alone.
    let core_only_files = format!(
        "files = [\"{}\"]",
        target.core
    );
    let full_files = format!(
        "files = [\"{}\", \"{}\"]",
        target.core, target.companion
    );
    for (files, editor_package) in [
        (full_files.as_str(), "gev-editor"),
        (core_only_files.as_str(), "gev-editor"),
        (full_files.as_str(), ""),
        (core_only_files.as_str(), ""),
    ] {
        let mut text = full.replace(full_files.as_str(), files);
        text = text.replace("editor_package = \"gev-editor\"", &format!("editor_package = \"{editor_package}\""));
        fs::write(&manifest_path, text).unwrap();
        let managed = ManagedInstall::open(&exe, home.root(), "0.1.0", target)
            .unwrap_or_else(|e| panic!("set ({files}, {editor_package:?}) refused: {e}"));
        assert_eq!(managed.manifest.has_companion(target), files == full_files);
        assert_eq!(managed.manifest.has_editor(), editor_package == "gev-editor");
        drop(managed);
    }
    // Sets that name no core, duplicate a member, reorder the pair or
    // name an unknown editor package are not managed sets.
    for (files, editor_package) in [
        (
            format!("files = [\"{}\"]", target.companion),
            "gev-editor".to_string(),
        ),
        (
            format!("files = [\"{}\", \"{}\"]", target.core, target.core),
            "gev-editor".to_string(),
        ),
        (
            format!("files = [\"{}\", \"{}\"]", target.companion, target.core),
            "gev-editor".to_string(),
        ),
        (full_files.clone(), "someone-else".to_string()),
    ] {
        let mut text = full.replace(full_files.as_str(), &files);
        text = text.replace(
            "editor_package = \"gev-editor\"",
            &format!("editor_package = \"{editor_package}\""),
        );
        fs::write(&manifest_path, text).unwrap();
        assert!(
            ManagedInstall::open(&exe, home.root(), "0.1.0", target).is_err(),
            "invalid set ({files}, {editor_package}) opened"
        );
    }
}

#[test]
fn subset_manifests_are_refused_by_the_a92_install_validation() {
    // The A9.2c engine's ManagedInstall::open predicate, mirrored:
    // it required the full set, so an older engine refuses every
    // subset installation at open — read-only, before anything is
    // modified — while the A9.3b validation accepts all four sets.
    let target = Target::native().unwrap();
    let legacy_accepts = |files: &[String], editor_package: &str| {
        files == [target.core.to_string(), target.companion.to_string()]
            && editor_package == "gev-editor"
    };
    for (companion, editor) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut files = vec![target.core.to_string()];
        if companion {
            files.push(target.companion.to_string());
        }
        let manifest = InstallManifest {
            channel: Channel::Stable,
            version: "0.1.0".into(),
            target: target.triple.into(),
            config_root: PathBuf::from("/config"),
            files: files.clone(),
            editor_package: if editor {
                "gev-editor".into()
            } else {
                String::new()
            },
        };
        assert!(manifest.set_is_valid(target));
        assert_eq!(
            legacy_accepts(&files, &manifest.editor_package),
            companion && editor,
            "legacy predicate for set ({companion}, {editor})"
        );
    }
}

#[test]
fn ignores_other_channels_drafts_and_downgrades() {
    let target = Target::native().unwrap();
    let mut server = Server::start(|_| {
        let entries = [
            record("v100.0.0", false, true, vec![]),
            record("v22.9.0-dev.11", true, false, vec![]),
            record("v2.10.0", false, false, vec![]),
            record("v2.9.0", false, false, vec![]),
            record("v22.9.0-dev.9", true, false, vec![]),
        ];
        BTreeMap::from([(
            LIST.into(),
            Reply::ok(serde_json::to_vec(&entries).unwrap()),
        )])
    });
    let client = server.client();
    // Missing target assets identify which version won. Sorting as strings
    // would report 2.9.0 or dev.9 here.
    assert!(client
        .select(Channel::Stable, &Version::parse("2.0.0").unwrap(), target, true, true)
        .err()
        .unwrap()
        .contains("v2.10.0"));
    assert!(client
        .select(Channel::Dev, &Version::parse("2.0.0").unwrap(), target, true, true)
        .err()
        .unwrap()
        .contains("v22.9.0-dev.11"));
    assert!(client
        .select(Channel::Stable, &Version::parse("2.10.0").unwrap(), target, true, true)
        .unwrap()
        .is_none());
    assert!(client
        .select(Channel::Dev, &Version::parse("22.9.0").unwrap(), target, true, true)
        .unwrap()
        .is_none());
    assert_eq!(server.finish().len(), 4);
}

#[test]
fn selects_newest_across_pages_and_rejects_bad_flags() {
    let target = Target::native().unwrap();
    let mut server = Server::start(|_| {
        let page = (0..100)
            .map(|patch| record(&format!("v0.1.{patch}"), false, false, vec![]))
            .collect::<Vec<_>>();
        BTreeMap::from([
            (LIST.into(), Reply::ok(serde_json::to_vec(&page).unwrap())),
            (
                LIST.replace("&page=1", "&page=2"),
                Reply::ok(serde_json::to_vec(&[record("v10.0.0", false, false, vec![])]).unwrap()),
            ),
        ])
    });
    let message = server
        .client()
        .select(Channel::Stable, &Version::parse("0.0.1").unwrap(), target, true, true)
        .err()
        .unwrap();
    assert!(message.contains("v10.0.0"), "{message}");
    assert_eq!(server.finish().len(), 2);
    for (tag, prerelease) in [
        ("v1.2.3-dev.1", false),
        ("v1.2.3", true),
        ("v1.2.3-rc.1", true),
    ] {
        let mut server = Server::start(|_| {
            BTreeMap::from([(
                LIST.into(),
                Reply::ok(serde_json::to_vec(&[record(tag, prerelease, false, vec![])]).unwrap()),
            )])
        });
        assert!(server
            .client()
            .select(Channel::Stable, &Version::parse("0.0.1").unwrap(), target, true, true)
            .is_err());
        assert_eq!(server.finish().len(), 1);
    }
}

#[test]
fn rejects_redirects_outside_github_cdn() {
    assert!(release::allowed_asset_redirect(
        "https://release-assets.githubusercontent.com/path?sig=sample"
    ));
    assert!(release::allowed_asset_redirect(
        "https://objects.githubusercontent.com/path"
    ));
    for url in [
        "http://release-assets.githubusercontent.com/path",
        "https://release-assets.githubusercontent.com.evil.test/path",
        "https://release-assets.githubusercontent.com@evil.test/path",
        "https://release-assets.githubusercontent.com:8443/path",
        "https://objects.githubusercontent.com/path#fragment",
        "//objects.githubusercontent.com/path",
    ] {
        assert!(!release::allowed_asset_redirect(url), "{url}");
    }
    let target = Target::native().unwrap();
    let mut server = Server::start(|origin| {
        let mut routes = bundle_routes(origin, target, "1.0.0", Channel::Stable, vec![9], vec![1]);
        routes.insert(
            format!("{DOWNLOAD}/v1.0.0/SHA256SUMS"),
            Reply {
                status: "302 Found",
                location: Some("http://127.0.0.1:1/denied"),
                bytes: vec![],
            },
        );
        routes
    });
    let candidate = server
        .client()
        .select(Channel::Stable, &Version::parse("0.0.1").unwrap(), target, true, true)
        .unwrap()
        .unwrap();
    assert!(server
        .client()
        .download(&candidate.sums)
        .err()
        .unwrap()
        .contains("CDN"));
    assert_eq!(server.finish().len(), 2);
}

/// Build one release archive (per-component or bundle) whose
/// payloads are this test binary — a valid native executable on
/// every platform — with the exact member schema package.py writes.
fn test_payload() -> Vec<u8> {
    // Header-valid native executable stub; macOS parses Mach-O, keep real exe there.
    #[cfg(target_os = "macos")]
    {
        fs::read(std::env::current_exe().unwrap()).unwrap()
    }
    #[cfg(windows)]
    {
        let mut v = vec![0u8; 4096];
        v[..2].copy_from_slice(b"MZ");
        v[60..64].copy_from_slice(&128u32.to_le_bytes());
        v[128..134].copy_from_slice(b"PE\0\0\x64\x86");
        v[150..152].copy_from_slice(&2u16.to_le_bytes());
        v[152..154].copy_from_slice(&[0x0b, 0x02]);
        v
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let mut v = vec![0u8; 4096];
        v[..4].copy_from_slice(b"\x7fELF");
        v[4..7].copy_from_slice(&[2, 1, 1]);
        v[16..18].copy_from_slice(&[2, 0]);
        v[18] = if cfg!(target_arch = "aarch64") { 183 } else { 62 };
        v
    }
}

fn component_archive(
    target: Target,
    kind: &str,
    version: &str,
    channel: Channel,
) -> (String, Vec<u8>) {
    let exe = test_payload();
    let channel = if channel == Channel::Stable {
        "stable"
    } else {
        "dev"
    };
    let metadata = format!(
        "schema = 1\nkind = \"{kind}\"\nversion = \"{version}\"\nchannel = \"{channel}\"\n\
         target = \"{}\"\nrevision = \"{}\"\nextension_contract = 1\n\n[compatibility]\n\
         gev = \"{version}\"\ngev-editor = \"{version}\"\nrrg = \"{version}\"\n",
        target.triple,
        "a".repeat(40)
    );
    // package.py ships the manifest rewritten for the one target.
    let editor_manifest = format!(
        "contract = 1\nid = \"gev-editor\"\nversion = \"{version}\"\n\n[executables]\n\
         {} = \"{}\"\n\n[commands]\nopen = []\nnew = [\"new\"]\n",
        target.triple, target.editor
    );
    let mut members: Vec<(String, u32, Vec<u8>)> = vec![
        ("release.toml".into(), 0o644, metadata.into_bytes()),
        ("LICENSE-APACHE".into(), 0o644, b"license".to_vec()),
        ("THIRD-PARTY-NOTICES".into(), 0o644, b"notices".to_vec()),
        (
            "RUST-STDLIB-COPYRIGHT.html".into(),
            0o644,
            b"std".to_vec(),
        ),
        ("licenses/x.txt".into(), 0o644, b"x".to_vec()),
    ];
    if kind == "gev" || kind == "bundle" {
        members.push((format!("bin/{}", target.core), 0o755, exe.clone()));
        members.push((target.installer.into(), 0o755, b"#!/bin/sh\n".to_vec()));
    }
    if kind == "rrg" || kind == "bundle" {
        members.push((format!("bin/{}", target.companion), 0o755, exe.clone()));
    }
    if kind == "gev-editor" || kind == "bundle" {
        members.push((
            format!("{}/extension.toml", archive::EDITOR_DIR),
            0o644,
            editor_manifest.into_bytes(),
        ));
        members.push((
            format!("{}/{}", archive::EDITOR_DIR, target.editor),
            0o755,
            exe.clone(),
        ));
    }
    let name = if kind == "bundle" {
        target.archive_name(&Version::parse(version).unwrap())
    } else {
        target.component_archive_name(kind, &Version::parse(version).unwrap())
    };
    (name, write_archive(&members))
}

#[cfg(unix)]
fn write_archive(members: &[(String, u32, Vec<u8>)]) -> Vec<u8> {
    let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut archive = tar::Builder::new(gzip);
    for (name, mode, bytes) in members {
        let mut header = tar::Header::new_ustar();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(bytes.len() as u64);
        header.set_mode(*mode);
        header.set_path(name).unwrap();
        header.set_cksum();
        archive.append(&header, bytes.as_slice()).unwrap();
    }
    archive.into_inner().unwrap().finish().unwrap()
}

#[cfg(windows)]
fn write_archive(members: &[(String, u32, Vec<u8>)]) -> Vec<u8> {
    use std::io::Write;
    let mut archive = rawzip::ZipArchiveWriter::new(Vec::new());
    for (name, mode, bytes) in members {
        let (mut entry, config) = archive
            .new_file(name)
            .unix_permissions(0o100000 | mode)
            .start()
            .unwrap();
        let mut writer = config.wrap(&mut entry);
        writer.write_all(bytes).unwrap();
        let (_, descriptor) = writer.finish().unwrap();
        entry.finish(descriptor).unwrap();
    }
    archive.finish().unwrap()
}

fn component_routes(
    origin: &str,
    target: Target,
    version: &str,
    channel: Channel,
    kinds: &[&str],
) -> (BTreeMap<String, Reply>, Vec<String>) {
    let mut archives = Vec::new();
    let mut sums = String::new();
    for kind in kinds {
        let (name, bytes) = component_archive(target, kind, version, channel);
        let digest = ring::digest::digest(&SHA256, &bytes);
        let hash: String = digest
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        sums.push_str(&format!("{hash}  {name}\n"));
        archives.push((name, bytes));
    }
    let sums_bytes = sums.into_bytes();
    let mut assets: Vec<Value> = archives
        .iter()
        .map(|(name, bytes)| {
            json!({"name": name, "size": bytes.len(), "browser_download_url": format!("{origin}{DOWNLOAD}/v{version}/{name}")})
        })
        .collect();
    assets.push(
        json!({"name": "SHA256SUMS", "size": sums_bytes.len(), "browser_download_url": format!("{origin}{DOWNLOAD}/v{version}/SHA256SUMS")}),
    );
    let release = record(&format!("v{version}"), channel == Channel::Dev, false, assets);
    let mut routes = BTreeMap::from([
        (
            LIST.into(),
            Reply::ok(serde_json::to_vec(&[release]).unwrap()),
        ),
        (
            format!("{DOWNLOAD}/v{version}/SHA256SUMS"),
            Reply::ok(sums_bytes),
        ),
    ]);
    let mut names = Vec::new();
    for (name, bytes) in archives {
        routes.insert(
            format!("{DOWNLOAD}/v{version}/{name}"),
            Reply::ok(bytes),
        );
        names.push(name);
    }
    (routes, names)
}

fn set_manifest(home: &Home, target: Target, companion: bool, editor: bool) {
    let manifest_path = home
        .root()
        .join("gev")
        .join(MANIFEST);
    let full = fs::read_to_string(&manifest_path).unwrap();
    let files = if companion {
        format!("files = [\"{}\", \"{}\"]", target.core, target.companion)
    } else {
        format!("files = [\"{}\"]", target.core)
    };
    let mut text = full.replace(
        &format!(
            "files = [\"{}\", \"{}\"]",
            target.core, target.companion
        ),
        &files,
    );
    if !editor {
        text = text.replace(
            "editor_package = \"gev-editor\"",
            "editor_package = \"\"",
        );
    }
    fs::write(manifest_path, text).unwrap();
}

/// A live registration the transaction machinery accepts as the
/// managed editor for `version`: the exact package shape the
/// installer writes, holding this test binary as the executable.
fn register_managed_editor(home: &Home, target: Target, version: &str) {
    let registration = home
        .root()
        .join(".config")
        .join(Channel::Stable.config_name())
        .join("extensions/gev-editor");
    let package = registration.join("package");
    fs::create_dir_all(&package).unwrap();
    let manifest = format!(
        "contract = 1\nid = \"gev-editor\"\nversion = \"{version}\"\n\n[executables]\n\
         {} = \"{}\"\n\n[commands]\nopen = []\nnew = [\"new\"]\n",
        target.triple, target.editor
    );
    fs::write(package.join("extension.toml"), manifest).unwrap();
    let executable = package.join(target.editor);
    fs::write(
        &executable,
        fs::read(std::env::current_exe().unwrap()).unwrap(),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(registration.join(".inherit-environment"), b"inherit\n").unwrap();
}

#[test]
fn component_update_downloads_and_applies_only_the_installed_set() {
    let target = Target::native().unwrap();
    let exe_bytes = test_payload();
    for (companion, editor) in [(false, false), (true, false), (false, true), (true, true)] {
        let home = Home::new();
        let exe = home.install(target, Channel::Stable, "0.1.0");
        set_manifest(&home, target, companion, editor);
        if editor {
            register_managed_editor(&home, target, "0.1.0");
        }
        let managed = ManagedInstall::open(&exe, home.root(), "0.1.0", target).unwrap();
        let mut server = Server::start(|origin| {
            component_routes(origin, target, "1.0.0", Channel::Stable, &["gev", "rrg", "gev-editor"]).0
        });
        let ready = prepare(&managed, &server.client()).unwrap().unwrap();
        let bundle = ready.stage.path().join("bundle");
        assert!(bundle.join("bin").join(target.core).is_file());
        assert_eq!(
            bundle.join("bin").join(target.companion).exists(),
            companion,
            "companion staged for set ({companion}, {editor})"
        );
        assert_eq!(
            bundle.join(archive::EDITOR_DIR).exists(),
            editor,
            "editor staged for set ({companion}, {editor})"
        );
        apply_prepared(&managed, &ready).unwrap();
        // Exactly the set's archives were requested: list, sums, and
        // one download per selected component.
        let requests = server.finish();
        let mut expected = 2 + 1; // list + sums + gev-core
        if companion {
            expected += 1;
        }
        if editor {
            expected += 1;
        }
        assert_eq!(requests.len(), expected, "set ({companion}, {editor}): {requests:?}");
        drop(managed);
        assert_eq!(fs::read(&exe).unwrap(), exe_bytes);
        if companion {
            assert_eq!(
                fs::read(exe.with_file_name(target.companion)).unwrap(),
                exe_bytes
            );
        }
        let after = fs::read_to_string(exe.with_file_name(MANIFEST)).unwrap();
        assert_eq!(after.contains("\"gev-editor\""), editor, "{after}");
        assert_eq!(after.contains(target.companion), companion, "{after}");
    }
}

#[test]
fn component_update_skips_the_editor_payload_when_none_is_managed() {
    // Hana's B3: the manifest claims the editor, but no managed
    // editor is registered (the user removed it, or registered an
    // alternative), so no managed editor will be updated. The
    // gev-editor archive is not downloaded, the transaction leaves
    // the registry alone, and the manifest's declared set is
    // unchanged.
    let target = Target::native().unwrap();
    let home = Home::new();
    let exe = home.install(target, Channel::Stable, "0.1.0");
    set_manifest(&home, target, true, true);
    let managed = ManagedInstall::open(&exe, home.root(), "0.1.0", target).unwrap();
    let mut server = Server::start(|origin| {
        component_routes(origin, target, "1.0.0", Channel::Stable, &["gev", "rrg", "gev-editor"]).0
    });
    let ready = prepare(&managed, &server.client()).unwrap().unwrap();
    let bundle = ready.stage.path().join("bundle");
    assert!(bundle.join("bin").join(target.core).is_file());
    assert!(bundle.join("bin").join(target.companion).is_file());
    assert!(!bundle.join(archive::EDITOR_DIR).exists());
    apply_prepared(&managed, &ready).unwrap();
    // list + sums + gev-core + rrg: no gev-editor download.
    let requests = server.finish();
    assert_eq!(requests.len(), 4, "{requests:?}");
    drop(managed);
    let config = home.root().join(".config").join(Channel::Stable.config_name());
    assert!(!config.join("extensions/gev-editor").exists());
    let after = fs::read_to_string(exe.with_file_name(MANIFEST)).unwrap();
    assert!(after.contains("\"gev-editor\""), "{after}");
}

#[test]
fn component_update_aborts_when_a_selected_component_is_missing() {
    let target = Target::native().unwrap();
    let home = Home::new();
    let exe = home.install(target, Channel::Stable, "0.1.0");
    let managed = ManagedInstall::open(&exe, home.root(), "0.1.0", target).unwrap();
    // The release ships components but not the rrg this full-set
    // installation needs: selection fails, nothing is applied.
    let server = Server::start(|origin| {
        component_routes(origin, target, "1.0.0", Channel::Stable, &["gev", "gev-editor"]).0
    });
    let error = prepare(&managed, &server.client()).err().unwrap();
    assert!(error.contains("rrg-1.0.0"), "{error}");
    assert_eq!(fs::read(&exe).unwrap(), b"current gev");
}

#[test]
fn checksum_failure_leaves_the_installed_files_and_registry_alone() {
    let target = Target::native().unwrap();
    let home = Home::new();
    let exe = home.install(target, Channel::Stable, "0.1.0");
    let managed = ManagedInstall::open(&exe, home.root(), "0.1.0", target).unwrap();
    let manifest = fs::read(exe.with_file_name(MANIFEST)).unwrap();
    let fake = vec![1, 2, 3, 4];
    let name = target.archive_name(&Version::parse("1.0.0").unwrap());
    let sums = format!("{}  {name}\n", "0".repeat(64));
    let mut server = Server::start(|origin| {
        bundle_routes(
            origin,
            target,
            "1.0.0",
            Channel::Stable,
            fake,
            sums.into_bytes(),
        )
    });
    let error = prepare(&managed, &server.client()).err().unwrap();
    assert!(error.contains("SHA-256 mismatch"));
    assert_eq!(server.finish().len(), 3);
    assert_eq!(fs::read(&exe).unwrap(), b"current gev");
    assert_eq!(
        fs::read(exe.with_file_name(target.companion)).unwrap(),
        b"current rrg"
    );
    assert_eq!(fs::read(exe.with_file_name(MANIFEST)).unwrap(), manifest);
    assert_eq!(fs::read_dir(exe.parent().unwrap()).unwrap().count(), 4); // managed files + lock
    let config = home.root().join(".config/gev");
    assert_eq!(
        fs::read(config.join("ai.toml")).unwrap(),
        b"provider configuration marker"
    );
    assert_eq!(
        fs::read(config.join("gevcard.toml")).unwrap(),
        b"credential marker"
    );
    assert_eq!(
        fs::read(config.join("extensions/third-party/keep")).unwrap(),
        b"extension marker"
    );
    assert_eq!(
        fs::read(config.join("extension-data/gev-editor/keep")).unwrap(),
        b"editor data marker"
    );
    assert!(!config.join("extensions/.registry.lock").exists());
}

#[test]
fn rejects_an_invalid_archive_even_when_its_checksum_matches() {
    let target = Target::native().unwrap();
    let home = Home::new();
    let exe = home.install(target, Channel::Stable, "0.1.0");
    let managed = ManagedInstall::open(&exe, home.root(), "0.1.0", target).unwrap();
    let bytes = b"not a bundle".to_vec();
    let digest = ring::digest::digest(&SHA256, &bytes);
    let hash: String = digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let name = target.archive_name(&Version::parse("1.0.0").unwrap());
    let sums = format!("{hash}  {name}\n");
    let mut server = Server::start(|origin| {
        bundle_routes(
            origin,
            target,
            "1.0.0",
            Channel::Stable,
            bytes,
            sums.into_bytes(),
        )
    });
    let error = prepare(&managed, &server.client()).err().unwrap();
    assert!(error.contains("cannot stage release archive"), "{error}");
    assert_eq!(server.finish().len(), 3);
    assert_eq!(fs::read_dir(exe.parent().unwrap()).unwrap().count(), 4);
}

#[test]
fn rejects_malformed_checksum_manifests() {
    let hash = "a".repeat(64);
    let valid = format!("{hash}  gev.zip\n");
    assert_eq!(
        release::expected_digest(valid.as_bytes(), "gev.zip").unwrap(),
        [0xaa; 32]
    );
    for invalid in [
        "malformed".into(),
        format!("{valid}{hash}  GEV.zip\n"),
        format!("{valid}{hash}  ../unsafe.zip\n"),
        format!("{valid}{hash}  C:\\unsafe.zip\n"),
        format!("{hash}  other.zip\n"),
        format!("{}  gev.zip\n", "z".repeat(64)),
    ] {
        assert!(release::expected_digest(invalid.as_bytes(), "gev.zip").is_err());
    }
}

#[test]
#[ignore = "requires a native A9.1b release bundle and SHA256SUMS"]
fn release_artifact() {
    let target = Target::native().unwrap();
    let directory =
        PathBuf::from(std::env::var_os("GEV_TEST_RELEASE_DIR").expect("GEV_TEST_RELEASE_DIR"));
    let version = crate::VERSION;
    let name = target.archive_name(&Version::parse(version).unwrap());
    let bytes = fs::read(directory.join(name)).unwrap();
    let sums = fs::read(directory.join("SHA256SUMS")).unwrap();
    let home = Home::new();
    let exe = home.install(target, Channel::Stable, "0.0.0");
    let managed = ManagedInstall::open(&exe, home.root(), "0.0.0", target).unwrap();
    let mut server = Server::start(|origin| {
        bundle_routes(origin, target, version, Channel::Stable, bytes, sums)
    });
    let staged = prepare(&managed, &server.client()).unwrap().unwrap();
    assert_eq!(staged.version.to_string(), version);
    let stage = staged.stage.path().to_owned();
    assert!(stage.join("bundle").join("bin").join(target.core).is_file());
    assert!(stage
        .join("bundle/extensions/gev-editor/extension.toml")
        .is_file());
    let bundle = stage.join("bundle");
    let metadata = bundle.join("release.toml");
    let original = fs::read_to_string(&metadata).unwrap();
    for incompatible in [
        original.replace("schema = 1", "schema = 2"),
        original.replace(target.triple, "unsupported-target"),
        original.replace("channel = \"stable\"", "channel = \"dev\""),
        original.replace(&format!("rrg = \"{version}\""), "rrg = \"99.0.0\""),
    ] {
        fs::write(&metadata, incompatible).unwrap();
        assert!(archive::validate(&bundle, target, Channel::Stable, &staged.version).is_err());
    }
    fs::write(&metadata, original).unwrap();
    let editor = bundle.join("extensions/gev-editor/extension.toml");
    let original = fs::read_to_string(&editor).unwrap();
    fs::write(&editor, original.replace("contract = 1", "contract = 2")).unwrap();
    assert!(archive::validate(&bundle, target, Channel::Stable, &staged.version).is_err());
    assert_eq!(fs::read(exe).unwrap(), b"current gev");
    drop(staged);
    assert!(!stage.exists());
    assert_eq!(server.finish().len(), 3);
}

#[test]
#[ignore = "requires two stable native CI bundles"]
fn transition_artifacts() {
    use std::process::Command;

    let target = Target::native().unwrap();
    let base = Version::parse(crate::VERSION).unwrap();
    let mut updated = base.clone();
    updated.patch += 1;
    let archive_server = |key, version: &Version| {
        let dir = PathBuf::from(std::env::var_os(key).expect(key));
        let bytes = fs::read(dir.join(target.archive_name(version))).unwrap();
        let sums = fs::read(dir.join("SHA256SUMS")).unwrap();
        Server::start(|origin| {
            bundle_routes(origin, target, &version.to_string(), Channel::Stable, bytes, sums)
        })
    };
    let home = Home::new();
    let scratch = home.install(target, Channel::Stable, "0.0.0");
    let config = home.root().join(".config/gev");
    let source = ManagedInstall::open(&scratch, home.root(), "0.0.0", target).unwrap();
    let mut server = archive_server("GEV_TEST_RELEASE_DIR", &base);
    let bundle = prepare(&source, &server.client()).unwrap().unwrap();
    let bundle = bundle.stage.path().join("bundle");
    let root = home.root().join("native-install");
    fs::create_dir(&root).unwrap();
    let packaged_core = bundle.join("bin").join(target.core);
    let exe = root.join(target.core);
    let companion = root.join(target.companion);
    let invoke = |command: &Path| {
        let mut cmd = Command::new(command);
        cmd.env("HOME", home.root()).env("GEV_CONFIG_DIR", &config);
        cmd
    };
    let run = |cmd: &mut Command| {
        let output = cmd.output().unwrap();
        assert!(output.status.success(), "{cmd:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    };
    let mut install = invoke(&packaged_core);
    install.args(["--managed-install", "stable"])
        .arg(&root).arg(bundle.join("bin")).arg(bundle.join(archive::EDITOR_DIR));
    run(&mut install);
    assert_eq!(server.finish().len(), 3);
    let editor_registration = config.join("extensions/gev-editor");
    let editor = editor_registration.join("package").join(target.editor);
    fs::remove_file(editor_registration.join(".inherit-environment")).unwrap();
    let markers = ["ai.toml", "gevcard.toml", "extensions/third-party/keep", "extension-data/gev-editor/keep"];
    let data: Vec<_> = markers.iter().map(|name| fs::read(config.join(name)).unwrap()).collect();
    let base_bytes = fs::read(&exe).unwrap();
    let base_companion = fs::read(&companion).unwrap();
    let base_editor = fs::read(&editor).unwrap();
    let check_version = |path: &Path, tool: &str, version: &Version| {
        let mut cmd = invoke(path);
        cmd.arg("--version");
        assert_eq!(run(&mut cmd).trim(), format!("{tool} {version}"));
    };
    check_version(&exe, "gev", &base);
    check_version(&companion, "rrg", &base);
    let managed = ManagedInstall::open(&exe, home.root(), &base.to_string(), target).unwrap();

    // Both production mutation entry points refuse a held installation lock.
    let mut concurrent = invoke(&exe);
    concurrent.arg("--update");
    let refused = concurrent.output().unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("cannot lock the managed installation"));
    let refused = install.output().unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("cannot lock the managed installation"));

    let mut server = archive_server("GEV_TEST_UPDATED_RELEASE_DIR", &updated);
    let ready = prepare(&managed, &server.client()).unwrap().unwrap();
    let stage = ready.stage.path().join("bundle");
    let expected_core = fs::read(stage.join("bin").join(target.core)).unwrap();
    let expected_companion = fs::read(stage.join("bin").join(target.companion)).unwrap();
    let expected_editor = fs::read(stage.join(archive::EDITOR_DIR).join(target.editor)).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
        let handle = fs::OpenOptions::new().read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(&companion).unwrap();
        let failure = apply_prepared(&managed, &ready).unwrap_err();
        assert!(failure.contains("restored the prior state"), "{failure}");
        assert!(fs::read(&exe).unwrap() == base_bytes);
        assert!(fs::read(&companion).unwrap() == base_companion);
        assert!(fs::read(&editor).unwrap() == base_editor);
        assert!(!root.join("update-in-progress.toml").exists());
        drop(handle);
    }
    apply_prepared(&managed, &ready).unwrap();
    assert_eq!(server.finish().len(), 3);
    drop(managed);
    check_version(&exe, "gev", &updated);
    check_version(&companion, "rrg", &updated);
    assert!(fs::read(&exe).unwrap() == expected_core);
    assert!(fs::read(&companion).unwrap() == expected_companion);
    assert!(fs::read(&editor).unwrap() == expected_editor);
    assert!(!editor_registration.join(".inherit-environment").exists());
    let mut rollback = invoke(&exe);
    rollback.arg("--rollback");
    let retained: Vec<_> = fs::read_dir(root.join("backup")).unwrap()
        .map(|entry| entry.unwrap().path()).filter(|path| path.is_dir()).collect();
    assert_eq!(retained.len(), 1);
    let old_marker = retained[0].join("before").join(MANIFEST);
    let bytes = fs::read(&old_marker).unwrap();
    fs::write(&old_marker, [bytes.as_slice(), b"\n# tampered backup\n"].concat()).unwrap();
    let refused = rollback.output().unwrap();
    assert!(!refused.status.success());
    // The tamper appends a TOML comment to the retained marker:
    // the refusal names the snapshotted marker's disagreement
    // with the journal (the A9.3b rollback check), not the live
    // image-seal wording this assertion carried in the A9.2 era.
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("snapshotted install marker disagrees with the journal"),
        "stderr was: {}",
        String::from_utf8_lossy(&refused.stderr)
    );
    check_version(&exe, "gev", &updated);
    fs::write(old_marker, bytes).unwrap();
    run(&mut rollback);
    check_version(&exe, "gev", &base);
    check_version(&companion, "rrg", &base);
    assert!(fs::read(&exe).unwrap() == base_bytes);
    assert!(fs::read(&companion).unwrap() == base_companion);
    assert!(fs::read(&editor).unwrap() == base_editor);
    assert!(!editor_registration.join(".inherit-environment").exists());
    for (marker, expected) in markers.into_iter().zip(data) {
        assert_eq!(fs::read(config.join(marker)).unwrap(), expected);
    }
    assert!(!home.root().join(".config/gev-dev").exists());
}

