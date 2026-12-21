//! Windows argument and environment encoding and direct-child ownership.

mod native;
pub use native::launch;
#[cfg(test)]
pub(crate) use native::launch_observed;

use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::path::Path;
use std::process::{ExitStatus, Output};
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, TerminateProcess, WaitForSingleObject, INFINITE,
};

use super::{Environment, LaunchSpec};

/// Windows `CreateProcessW` command-line ceiling, counted in UTF-16 code
/// units including the terminating NUL.
const COMMAND_LINE_MAX_UTF16: usize = 32_767;

/// Windows `CreateProcessW` environment-block ceiling, counted in UTF-16 code
/// units including the final double NUL.
const ENVIRONMENT_BLOCK_MAX_UTF16: usize = 32_767;

/// Owns the direct process handle and any untaken readers. Dropping these
/// handles neither waits for nor terminates the child.
pub struct Child {
    process: OwnedHandle,
    id: u32,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
}

impl Child {
    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.stderr.take()
    }

    fn status(&self, timeout: u32) -> io::Result<Option<ExitStatus>> {
        let process = self.process.as_raw_handle();
        // SAFETY: the process handle remains owned throughout both calls.
        // Check signalling first, since STILL_ACTIVE (259) is a valid exit.
        match unsafe { WaitForSingleObject(process, timeout) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut code = 0;
                if unsafe { GetExitCodeProcess(process, &mut code) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(Some(ExitStatus::from_raw(code)))
            }
            _ => Err(io::Error::last_os_error()),
        }
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.status(INFINITE)?
            .ok_or_else(|| io::Error::other("infinite wait timed out"))
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.status(0)
    }

    /// Terminate only this direct child, tolerating an already exited child.
    pub fn kill(&mut self) -> io::Result<()> {
        // SAFETY: use the original owned handle, never a potentially recycled PID.
        if unsafe { TerminateProcess(self.process.as_raw_handle(), 1) } != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32)
            && matches!(self.try_wait(), Ok(Some(_)))
        {
            return Ok(());
        }
        Err(error)
    }

    /// Drain all untaken pipes before waiting. A second reader is needed
    /// only when either stream could block the other.
    pub fn wait_with_output(mut self) -> io::Result<Output> {
        fn drain(mut reader: impl Read) -> io::Result<Vec<u8>> {
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes)?;
            Ok(bytes)
        }

        let (stdout, stderr) = match (self.take_stdout(), self.take_stderr()) {
            (Some(out), Some(err)) => {
                let worker = std::thread::Builder::new().spawn(move || drain(err))?;
                let stdout = drain(out);
                let stderr = worker
                    .join()
                    .map_err(|_| io::Error::other("stderr reader panicked"))?;
                (stdout?, stderr?)
            }
            (Some(out), None) => (drain(out)?, Vec::new()),
            (None, Some(err)) => (Vec::new(), drain(err)?),
            (None, None) => (Vec::new(), Vec::new()),
        };
        Ok(Output {
            status: self.wait()?,
            stdout,
            stderr,
        })
    }
}

pub struct ChildStdout(io::PipeReader);
pub struct ChildStderr(io::PipeReader);

impl Read for ChildStdout {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Read for ChildStderr {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

fn validate_program(program: &Path) -> Result<(), String> {
    if program.as_os_str().is_empty() {
        return Err("launch program is empty; refusing".to_string());
    }
    if !program.is_absolute() {
        return Err(
            "launch program is not an already-selected absolute path; refusing".to_string(),
        );
    }
    if program.as_os_str().encode_wide().any(|unit| unit == 0) {
        return Err("launch program contains NUL; refusing".to_string());
    }
    Ok(())
}

fn push_windows_quoted_arg(line: &mut Vec<u16>, arg: &OsStr) {
    let units: Vec<u16> = arg.encode_wide().collect();
    let needs_quotes = units.is_empty()
        || units
            .iter()
            .any(|&unit| unit == b' ' as u16 || unit == b'\t' as u16 || unit == b'"' as u16);
    if !needs_quotes {
        line.extend(units);
        return;
    }
    line.push(b'"' as u16);
    let mut backslashes = 0usize;
    for unit in units {
        if unit == b'\\' as u16 {
            backslashes += 1;
        } else if unit == b'"' as u16 {
            for _ in 0..=backslashes {
                line.push(b'\\' as u16);
            }
            line.push(b'"' as u16);
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                line.push(b'\\' as u16);
            }
            backslashes = 0;
            line.push(unit);
        }
    }
    // Backslashes immediately before the closing quote must be doubled so
    // the quote terminates the argument instead of being escaped.
    for _ in 0..backslashes * 2 {
        line.push(b'\\' as u16);
    }
    line.push(b'"' as u16);
}

/// Encode an already-selected absolute program and its argv as a mutable
/// NUL-terminated UTF-16 Windows command line.
///
/// The exact `OsStr` UTF-16 code units are preserved, including non-BMP
/// surrogate pairs and unpaired Windows-native code units. The encoders only
/// validate representability (no embedded NUL) and the Windows command-line
/// ceiling; no PATH/PATHEXT search, extension addition, canonicalization or
/// alternate quoting mode is applied.
pub(crate) fn encode_command_line(program: &Path, args: &[OsString]) -> Result<Vec<u16>, String> {
    validate_program(program)?;
    let mut line = Vec::new();
    push_windows_quoted_arg(&mut line, program.as_os_str());
    for (index, arg) in args.iter().enumerate() {
        if arg.as_os_str().encode_wide().any(|unit| unit == 0) {
            return Err(format!("launch argument {index} contains NUL; refusing"));
        }
        line.push(b' ' as u16);
        push_windows_quoted_arg(&mut line, arg.as_os_str());
    }
    line.push(0);
    if line.len() > COMMAND_LINE_MAX_UTF16 {
        return Err(format!(
            "Windows command line representation is {} UTF-16 code units including the \
             terminator, exceeding the {} UTF-16 code-unit limit; refusing",
            line.len(),
            COMMAND_LINE_MAX_UTF16
        ));
    }
    Ok(line)
}

fn is_well_formed_utf16(units: &[u16]) -> bool {
    char::decode_utf16(units.iter().copied()).all(|decoded| decoded.is_ok())
}

fn env_names_equal(a: &OsStr, b: &OsStr) -> bool {
    let a: Vec<u16> = a.encode_wide().collect();
    let b: Vec<u16> = b.encode_wide().collect();
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(&a, &b)| {
            if a == b {
                return true;
            }
            if a >= 0x80 || b >= 0x80 {
                return false;
            }
            let a = a as u8;
            let b = b as u8;
            a.is_ascii_alphabetic()
                && b.is_ascii_alphabetic()
                && a.to_ascii_lowercase() == b.to_ascii_lowercase()
        })
}

/// Validate replacement environment entries under Windows rules: nonempty
/// names without `=` or NUL, values without NUL, well-formed representable
/// UTF-16, and no case-insensitive duplicate names. Errors name only the
/// entry index and defect class, never the content.
fn validate_environment(env: &[(OsString, OsString)]) -> Result<(), String> {
    for (index, (name, value)) in env.iter().enumerate() {
        let name_units: Vec<u16> = name.encode_wide().collect();
        let value_units: Vec<u16> = value.encode_wide().collect();
        if name_units.is_empty() {
            return Err(format!(
                "launch environment entry {index} has an empty name; refusing"
            ));
        }
        if !is_well_formed_utf16(&name_units) || !is_well_formed_utf16(&value_units) {
            return Err(format!(
                "launch environment entry {index} has unrepresentable UTF-16; refusing"
            ));
        }
        if name_units.contains(&0) || name_units.contains(&(b'=' as u16)) {
            return Err(format!(
                "launch environment entry {index} has an unrepresentable name; refusing"
            ));
        }
        if value_units.contains(&0) {
            return Err(format!(
                "launch environment entry {index} has an unrepresentable value; refusing"
            ));
        }
        for (later_index, (other, _)) in env.iter().enumerate().skip(index + 1) {
            if env_names_equal(name, other) {
                return Err(format!(
                    "launch environment entries {index} and {later_index} duplicate a name \
                     under the Windows comparison; refusing"
                ));
            }
        }
    }
    Ok(())
}

/// Encode a complete replacement environment as a sorted double-NUL-terminated
/// UTF-16 Windows environment block. An empty replacement environment encodes
/// as the explicit cleared block `[0, 0]`.
pub(crate) fn encode_environment_block(env: &[(OsString, OsString)]) -> Result<Vec<u16>, String> {
    validate_environment(env)?;
    let mut entries: Vec<(String, String, Vec<u16>, Vec<u16>)> = env
        .iter()
        .map(|(name, value)| {
            let name_units: Vec<u16> = name.encode_wide().collect();
            let value_units: Vec<u16> = value.encode_wide().collect();
            let original = String::from_utf16_lossy(&name_units);
            let sort_key = original.to_uppercase();
            (sort_key, original, name_units, value_units)
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    if entries.is_empty() {
        return Ok(vec![0, 0]);
    }
    let mut block = Vec::new();
    for (_, _, name, value) in entries {
        block.extend(name);
        block.push(b'=' as u16);
        block.extend(value);
        block.push(0);
    }
    block.push(0);
    if block.len() > ENVIRONMENT_BLOCK_MAX_UTF16 {
        return Err(format!(
            "Windows environment block representation is {} UTF-16 code units including \
             terminators, exceeding the {} UTF-16 code-unit limit; refusing",
            block.len(),
            ENVIRONMENT_BLOCK_MAX_UTF16
        ));
    }
    Ok(block)
}

/// Encode the environment policy: inheritance supplies no block (the native
/// launcher passes a null environment pointer in SE2-H1b), while replacement
/// encodes the complete block, including the cleared empty block.
pub(crate) fn encode_environment(env: &Environment) -> Result<Option<Vec<u16>>, String> {
    match env {
        Environment::Inherit => Ok(None),
        Environment::Replace(entries) => encode_environment_block(entries).map(Some),
    }
}

#[cfg(test)]
mod native_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::{Console, Stdio};
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::process::{Command, Stdio as StdStdio};
    use std::sync::OnceLock;

    fn decode_command_line(line: &[u16]) -> String {
        assert_eq!(line.last(), Some(&0));
        String::from_utf16(&line[..line.len() - 1]).unwrap()
    }

    fn decode_environment_block(block: &[u16]) -> Vec<String> {
        assert!(block.len() >= 2);
        assert_eq!(block[block.len() - 1], 0);
        assert_eq!(block[block.len() - 2], 0);
        if block.len() == 2 {
            return Vec::new();
        }
        block[..block.len() - 2]
            .split(|&unit| unit == 0)
            .map(|part| String::from_utf16(part).unwrap())
            .collect()
    }

    fn wide_units(value: &str) -> Vec<u16> {
        value.encode_utf16().collect()
    }

    #[test]
    fn command_line_covers_empty_args_spaces_embedded_quotes_and_trailing_backslashes() {
        let program = Path::new(r"C:\Selected\Tool.EXE");
        assert_eq!(
            encode_command_line(program, &[]).unwrap(),
            wide_units(r"C:\Selected\Tool.EXE")
                .into_iter()
                .chain([0])
                .collect::<Vec<_>>()
        );

        let args = vec![
            OsString::from(""),
            OsString::from("plain"),
            OsString::from("a b"),
            OsString::from("quote\"inside"),
            OsString::from(""),
            OsString::from("trail\\"),
            OsString::from("trail space\\"),
            OsString::from("trail2 space\\\\"),
            OsString::from("a \"b\"\\"),
        ];
        let line = encode_command_line(program, &args).unwrap();
        assert_eq!(
            decode_command_line(&line),
            r#"C:\Selected\Tool.EXE "" plain "a b" "quote\"inside" "" trail\ "trail space\\" "trail2 space\\\\" "a \"b\"\\""#
        );

        let space_program = Path::new(r"C:\Program Files\Selected Tool\Tool.EXE");
        let line = encode_command_line(space_program, &[OsString::from("x")]).unwrap();
        assert_eq!(
            decode_command_line(&line),
            r#""C:\Program Files\Selected Tool\Tool.EXE" x"#
        );
    }

    #[test]
    fn command_line_preserves_unicode_and_native_windows_string_units() {
        let program = Path::new(r"C:\Program Files\世界\gev.exe");
        let native_unpaired = OsString::from_wide(&[0x0041, 0xD800, 0x0042]);
        let args = vec![OsString::from("世界 héllo 😀"), native_unpaired.clone()];
        let line = encode_command_line(program, &args).unwrap();

        let mut expected = Vec::new();
        expected.push(b'"' as u16);
        expected.extend(wide_units(r"C:\Program Files\世界\gev.exe"));
        expected.push(b'"' as u16);
        expected.push(b' ' as u16);
        expected.push(b'"' as u16);
        expected.extend(wide_units("世界 héllo 😀"));
        expected.push(b'"' as u16);
        expected.push(b' ' as u16);
        expected.extend(native_unpaired.encode_wide());
        expected.push(0);
        assert_eq!(line, expected);
        assert!(!line.contains(&(0xFFFD as u16)));
    }

    #[test]
    fn environment_encoding_handles_inherit_cleared_replacement_ordering_and_limits() {
        assert_eq!(encode_environment(&Environment::Inherit).unwrap(), None);
        assert_eq!(
            encode_environment(&Environment::Replace(Vec::new())).unwrap(),
            Some(vec![0, 0])
        );

        let entries = vec![
            (OsString::from("zeta"), OsString::from("3")),
            (OsString::from("Alpha"), OsString::from("1")),
            (OsString::from("beta"), OsString::from("2")),
            (OsString::from("GEV_世界"), OsString::from("héllo 😀")),
        ];
        let block = encode_environment(&Environment::Replace(entries))
            .unwrap()
            .unwrap();
        let decoded = decode_environment_block(&block);
        assert_eq!(
            decoded,
            vec!["Alpha=1", "beta=2", "GEV_世界=héllo 😀", "zeta=3"]
        );

        let limit = ENVIRONMENT_BLOCK_MAX_UTF16;
        let value = "v".repeat(limit - 4);
        let exact = vec![(OsString::from("K"), OsString::from(value))];
        let block = encode_environment_block(&exact).unwrap();
        assert_eq!(block.len(), limit);
        let over = vec![(
            OsString::from("K"),
            OsString::from(format!("SECRET_MARKER_{}", "v".repeat(limit - 3))),
        )];
        let err = encode_environment_block(&over).unwrap_err();
        assert!(err.contains("32767") && err.contains("limit"), "{err}");
        assert!(!err.contains("SECRET_MARKER"), "{err}");
    }

    #[test]
    fn environment_validation_rejects_invalid_input_content_free() {
        let cases: Vec<Vec<(OsString, OsString)>> = vec![
            vec![(OsString::from(""), OsString::from("secret-value"))],
            vec![(OsString::from("A=B"), OsString::from("secret-value"))],
            vec![(OsString::from("A\0B"), OsString::from("secret-value"))],
            vec![(OsString::from("A"), OsString::from("secret\0value"))],
            vec![
                (OsString::from("Path"), OsString::from("one")),
                (OsString::from("PATH"), OsString::from("two")),
            ],
            vec![(
                OsString::from_wide(&[0xD800]),
                OsString::from("secret-value"),
            )],
            vec![(OsString::from("A"), OsString::from_wide(&[0xD800]))],
        ];
        for env in cases {
            let err = encode_environment_block(&env).expect_err("malformed env must refuse");
            assert!(!err.contains("secret-value"), "{err}");
            assert!(!err.contains("PATH"), "{err}");
        }
    }

    #[test]
    fn command_line_rejects_invalid_input_and_enforces_large_valid_limit() {
        let args = [OsString::from("ok")];
        assert!(encode_command_line(Path::new(""), &args).is_err());
        assert!(encode_command_line(Path::new(r"relative\tool.exe"), &args).is_err());
        let nul_program = PathBuf::from(OsString::from_wide(
            &wide_units(r"C:\tool\")
                .into_iter()
                .chain([0])
                .chain(wide_units("tool.exe"))
                .collect::<Vec<_>>(),
        ));
        let err = encode_command_line(&nul_program, &args).unwrap_err();
        assert!(err.contains("NUL"), "{err}");
        let err = encode_command_line(
            Path::new(r"C:\Selected\tool.exe"),
            &[OsString::from("secret\0value")],
        )
        .unwrap_err();
        assert!(err.contains("NUL") && !err.contains("secret"), "{err}");

        let program = Path::new(r"C:\selected\rrg.exe");
        let program_len = program.as_os_str().encode_wide().count();
        let limit = COMMAND_LINE_MAX_UTF16;
        let exact_len = limit - program_len - 1 - 1;
        let exact = vec![OsString::from("x".repeat(exact_len))];
        let line = encode_command_line(program, &exact).unwrap();
        assert_eq!(line.len(), limit);
        let over = vec![OsString::from(format!(
            "SECRET_MARKER_{}",
            "x".repeat(exact_len)
        ))];
        let err = encode_command_line(program, &over).unwrap_err();
        assert!(err.contains("32767") && err.contains("limit"), "{err}");
        assert!(!err.contains("SECRET_MARKER"), "{err}");
    }

    #[test]
    fn selected_executable_identity_is_not_resolved_recanonicalized_or_rewritten() {
        let selected = PathBuf::from(r"C:\Selected\Dir\..\RRG");
        let spec = LaunchSpec {
            program: selected.clone(),
            args: vec![
                OsString::from("--json"),
                OsString::from("-d"),
                OsString::from("32"),
            ],
            env: Environment::Inherit,
            cwd: None,
            stdin: Stdio::Null,
            stdout: Stdio::Pipe,
            stderr: Stdio::Pipe,
            console: Console::Parent,
        };
        assert_eq!(spec.program, selected);
        let line = encode_command_line(&spec.program, &spec.args).unwrap();
        assert_eq!(
            decode_command_line(&line),
            r"C:\Selected\Dir\..\RRG --json -d 32"
        );
        assert!(!decode_command_line(&line).contains(".exe"));

        let verbatim = Path::new(r"\\?\C:\Long Path\Tool.EXE");
        let line = encode_command_line(verbatim, &[]).unwrap();
        assert_eq!(decode_command_line(&line), r#""\\?\C:\Long Path\Tool.EXE""#);
    }

    #[test]
    fn environment_encoding_matches_transport_expectations() {
        use crate::exec::windows::transport::build_windows_environment_block;

        let valid_cases = vec![
            Vec::new(),
            vec![
                (OsString::from("zeta"), OsString::from("3")),
                (OsString::from("Alpha"), OsString::from("1")),
                (OsString::from("beta"), OsString::from("2")),
            ],
            vec![
                (OsString::from("Path"), OsString::from(r"C:\Windows")),
                (OsString::from("GEV_世界"), OsString::from("héllo 😀")),
            ],
        ];
        for env in valid_cases {
            assert_eq!(
                encode_environment_block(&env).unwrap(),
                build_windows_environment_block(&env).unwrap()
            );
        }
        let invalid_cases = vec![
            vec![(OsString::from(""), OsString::from("x"))],
            vec![(OsString::from("A=B"), OsString::from("x"))],
            vec![
                (OsString::from("Path"), OsString::from("one")),
                (OsString::from("PATH"), OsString::from("two")),
            ],
            vec![(OsString::from("A"), OsString::from_wide(&[0xD800]))],
        ];
        for env in invalid_cases {
            assert!(encode_environment_block(&env).is_err());
            assert!(build_windows_environment_block(&env).is_err());
        }
    }

    const HELPER_SOURCE: &str = r#"
use std::ffi::OsStr;
use std::fmt::Write as FmtWrite;
use std::io::Write as IoWrite;
use std::os::windows::ffi::OsStrExt;

fn hex(value: &OsStr) -> String {
    let mut out = String::new();
    for unit in value.encode_wide() {
        let _ = write!(&mut out, "{unit:04X}");
    }
    out
}

fn main() {
    use std::io::Read;
    use std::time::Duration;
    let mut args = std::env::args_os().skip(1);
    match args.next().as_deref().and_then(OsStr::to_str) {
        Some("--exit") => std::process::exit(args.next().unwrap().to_str().unwrap().parse().unwrap()),
        Some("--sleep") => return std::thread::sleep(Duration::from_secs(5)),
        Some("--fill") => {
            // A sequential drain must fail in bounded time, in either order.
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_secs(8));
                std::process::exit(77)
            });
            for _ in 0..32 {
                std::io::stdout().write_all(&[b'o'; 8192]).unwrap();
                std::io::stderr().write_all(&[b'e'; 8192]).unwrap();
            }
            return;
        }
        Some("--streams") => {
            use std::os::windows::io::AsRawHandle;
            #[link(name = "kernel32")]
            extern "system" { fn GetFileType(handle: *mut core::ffi::c_void) -> u32; }
            let types = [std::io::stdin().as_raw_handle(), std::io::stdout().as_raw_handle(),
                         std::io::stderr().as_raw_handle()].map(|h| unsafe { GetFileType(h) });
            let mut input = String::new();
            std::io::stdin().read_to_string(&mut input).unwrap();
            print!("out:{input}");
            eprint!("err:{input}");
            std::fs::write(args.next().unwrap(), format!("{types:?}")).unwrap();
            return;
        }
        Some("--cwd") => return print!("{}", hex(std::env::current_dir().unwrap().as_os_str())),
        _ => {}
    }
    let mut out = String::new();
    for arg in std::env::args_os() {
        out.push_str("ARG ");
        out.push_str(&hex(&arg));
        out.push('\n');
    }
    for (name, value) in std::env::vars_os() {
        out.push_str("ENV ");
        out.push_str(&hex(&name));
        out.push(' ');
        out.push_str(&hex(&value));
        out.push('\n');
    }
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(out.as_bytes()).unwrap();
}
"#;

    static HELPER_EXE: OnceLock<PathBuf> = OnceLock::new();

    pub(super) fn helper_exe() -> &'static Path {
        HELPER_EXE.get_or_init(|| {
            let base = std::env::temp_dir().join(format!(
                "gev-se2h1a-diff-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let dir = base.join("helper dir");
            std::fs::create_dir_all(&dir).unwrap();
            let source = base.join("helper.rs");
            let binary = dir.join("helper.exe");
            std::fs::write(&source, HELPER_SOURCE).unwrap();
            let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
            let output = Command::new(rustc)
                .arg("--edition=2021")
                .arg(&source)
                .arg("-o")
                .arg(&binary)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "helper compile failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            binary
        })
    }

    fn decode_hex_units(hex: &str) -> Vec<u16> {
        assert_eq!(hex.len() % 4, 0, "{hex:?}");
        hex.as_bytes()
            .chunks_exact(4)
            .map(|chunk| u16::from_str_radix(std::str::from_utf8(chunk).unwrap(), 16).unwrap())
            .collect()
    }

    pub(super) fn hex_to_os(hex: &str) -> OsString {
        OsString::from_wide(&decode_hex_units(hex))
    }

    pub(super) struct HelperReport {
        pub(super) args: Vec<OsString>,
        pub(super) env: Vec<(OsString, OsString)>,
    }

    pub(super) fn parse_helper_output(stdout: &[u8]) -> HelperReport {
        let text = String::from_utf8(stdout.to_vec()).unwrap();
        let mut args = Vec::new();
        let mut env = Vec::new();
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("ARG ") {
                args.push(hex_to_os(rest));
            } else if let Some(rest) = line.strip_prefix("ENV ") {
                let (name, value) = rest.split_once(' ').unwrap();
                env.push((hex_to_os(name), hex_to_os(value)));
            } else {
                panic!("unexpected helper output line: {line:?}");
            }
        }
        HelperReport { args, env }
    }

    #[link(name = "shell32")]
    extern "system" {
        fn CommandLineToArgvW(command_line: *const u16, argc: *mut i32) -> *mut *mut u16;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(memory: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    }

    fn parse_with_command_line_to_argv(line: &[u16]) -> Vec<OsString> {
        let mut argc = 0i32;
        let argv = unsafe { CommandLineToArgvW(line.as_ptr(), &mut argc) };
        assert!(!argv.is_null(), "CommandLineToArgvW failed");
        let mut parsed = Vec::new();
        for index in 0..(argc as usize) {
            let ptr = unsafe { *argv.add(index) };
            let mut len = 0usize;
            while unsafe { *ptr.add(len) } != 0 {
                len += 1;
            }
            let units = unsafe { std::slice::from_raw_parts(ptr, len) };
            parsed.push(OsString::from_wide(units));
        }
        unsafe {
            LocalFree(argv.cast());
        }
        parsed
    }

    pub(super) fn run_standard_helper(
        args: &[OsString],
        env: Option<&[(OsString, OsString)]>,
    ) -> HelperReport {
        let mut command = Command::new(helper_exe());
        command.args(args);
        command.stdout(StdStdio::piped()).stderr(StdStdio::piped());
        if let Some(env) = env {
            command.env_clear();
            command.envs(env.iter().cloned());
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "helper failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        parse_helper_output(&output.stdout)
    }

    #[test]
    fn differential_command_line_matches_test_only_standard_launch() {
        let args = vec![
            OsString::new(),
            OsString::from("plain"),
            OsString::from("a b"),
            OsString::from("quote\"inside"),
            OsString::from("trail\\"),
            OsString::from("trail space\\"),
            OsString::from("trail2 space\\\\"),
            OsString::from("a \"b\"\\"),
            OsString::from("世界 héllo 😀"),
            OsString::from("tab\tinside"),
        ];
        let standard = run_standard_helper(&args, None);
        let encoded = encode_command_line(helper_exe(), &args).unwrap();
        let launcher_parsed = parse_with_command_line_to_argv(&encoded);
        assert_eq!(launcher_parsed, standard.args);
    }

    #[test]
    fn differential_environment_matches_test_only_standard_launch() {
        let standard_cleared = run_standard_helper(&[], Some(&[]));
        assert!(
            standard_cleared.env.is_empty(),
            "env_clear left entries: {:?}",
            standard_cleared.env
        );
        assert_eq!(
            decode_environment_block(&encode_environment_block(&[]).unwrap()),
            Vec::<String>::new()
        );

        let entries = vec![
            (OsString::from("zeta"), OsString::from("3")),
            (OsString::from("Alpha"), OsString::from("1")),
            (OsString::from("beta"), OsString::from("2")),
            (OsString::from("GEV_世界"), OsString::from("héllo 😀")),
        ];
        let standard = run_standard_helper(&[], Some(&entries));
        let mut expected: Vec<(OsString, OsString)> =
            decode_environment_block(&encode_environment_block(&entries).unwrap())
                .into_iter()
                .map(|entry| {
                    let (name, value) = entry.split_once('=').unwrap();
                    (OsString::from(name), OsString::from(value))
                })
                .collect();
        let mut observed = standard.env;
        expected.sort();
        observed.sort();
        assert_eq!(observed, expected);
    }
}
