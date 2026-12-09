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
        .select(Channel::Stable, &Version::parse("2.0.0").unwrap(), target)
        .err()
        .unwrap()
        .contains("v2.10.0"));
    assert!(client
        .select(Channel::Dev, &Version::parse("2.0.0").unwrap(), target)
        .err()
        .unwrap()
        .contains("v22.9.0-dev.11"));
    assert!(client
        .select(Channel::Stable, &Version::parse("2.10.0").unwrap(), target)
        .unwrap()
        .is_none());
    assert!(client
        .select(Channel::Dev, &Version::parse("22.9.0").unwrap(), target)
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
        .select(Channel::Stable, &Version::parse("0.0.1").unwrap(), target)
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
            .select(Channel::Stable, &Version::parse("0.0.1").unwrap(), target)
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
        .select(Channel::Stable, &Version::parse("0.0.1").unwrap(), target)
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
