use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::{Command, Stdio};

use gev_ai::retrieval::HostDocument;

// ---- The path-like rejection (R3.2) --------------
//
// Local and pure: no config load, no network. A
// mistyped path must never become a paid API
// request, and there is no implicit editor routing
// for it to fall into instead.

/// File extensions the outline support recognises,
/// kept as a small local list in this package
/// (Jojo's A8a.1 note: gev does NOT take an rrg
/// dependency to share this list).
const KNOWN_EXTENSIONS: &[&str] = &[
    "rs", "go", "py", "js", "mjs", "cjs", "ts", "tsx", "jsx", "c", "h", "cc", "cpp", "cxx",
    "hpp", "java", "rb", "php", "swift", "kt", "kts", "scala", "sh", "bash", "zsh", "ps1",
    "html", "htm", "css", "scss", "less", "md", "markdown", "toml", "json", "yaml", "yml",
    "xml", "lua", "pl", "r", "sql", "hs", "ml", "ex", "exs", "erl", "clj", "dart", "vue",
    "svelte", "zig", "cs", "fs", "fsx", "vb", "bat", "cmd",
];

pub(super) fn token_is_path_like(token: &str) -> bool {
    if token.contains('/') || token.contains('\\') {
        return true;
    }
    if let Some(ext) = Path::new(token)
        .extension()
        .and_then(|e| e.to_str())
    {
        if KNOWN_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()) {
            return true;
        }
    }
    Path::new(token).exists()
}

/// The input to name in the rejection message,
/// when the implicit-ask tokens are path-like:
/// a single path-like token, or the two-path-token
/// shape (first AND second tokens path-like).
pub(super) fn path_like_input(tokens: &[String]) -> Option<String> {
    match tokens.len() {
        0 => None,
        1 => {
            if token_is_path_like(&tokens[0]) {
                Some(tokens[0].clone())
            } else {
                None
            }
        }
        _ => {
            if token_is_path_like(&tokens[0]) && token_is_path_like(&tokens[1]) {
                Some(format!("{} {}", tokens[0], tokens[1]))
            } else {
                None
            }
        }
    }
}

// ---- Optional rrg discovery ----------------------

pub(super) fn rrg_file_name() -> String {
    format!("rrg{}", std::env::consts::EXE_SUFFIX)
}

pub(super) fn locate_rrg_from(exe_dir: Option<&Path>, path_var: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let name = rrg_file_name();
    exe_dir
        .into_iter()
        .map(Path::to_owned)
        .chain(path_var.into_iter().flat_map(std::env::split_paths))
        .map(|dir| dir.join(&name))
        .find(|candidate| candidate.is_file())
}

fn locate_rrg() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    locate_rrg_from(
        exe.as_deref().and_then(Path::parent),
        std::env::var_os("PATH").as_deref(),
    )
}

// ---- The ask host --------------------------------
//
// The A6h second-host scenario with a real main:
// fresh checked slice load → the one snapshot
// assembly (merged_with_state / resolve_for_use)
// → the provider-driven credential classes → a
// Session over an empty document, driven to the
// end of the turn, rendering only the committed
// Final answer.

pub(super) struct EmptyDoc;

impl HostDocument for EmptyDoc {
    fn source_lines(&self) -> &[String] {
        &[]
    }

    fn section_entries(&self) -> Vec<gev_ai::retrieval::SectionEntry> {
        Vec::new()
    }

    fn find_match_lines(&self, _term: &str) -> Vec<usize> {
        Vec::new()
    }
}

// ---- Document snapshots (A8f) --------------------
//
// A document turn serves ONE snapshot: the bytes
// gev read at invocation start. Its identity is
// its CONTENT HASH — FNV-1a over the raw bytes,
// the same function rrg reports in its JSON
// outline — never mtime+length. Structure for a
// source file comes from the rrg SUBPROCESS under
// the contract written in docs/archive/checkpoints/A8F-RECOVERY.md (C1–C8):
// one `rrg --json -d 32 <path>` invocation whose
// reported hash and total lines must equal the
// snapshot's before its sections are trusted; a
// mismatch is the malformed class and degrades to
// the plain document (no retry, no refusal).
// After that check the original path is never read again —
// every NEED fetch (lines, section, find) is
// served from the snapshot in-process, so a file
// changing on disk mid-turn cannot leak into the
// turn. gev links no part of rrg for any of this.

/// FNV-1a 64-bit over `data`, first 6 hex chars of
/// the 16-digit form — rrg's `fnv1a_hex`, mirrored
/// (gev cannot link rrg to share it; the algorithm
/// is the contract's identity function, C3/C4, and
/// the mirror is pinned against values the real
/// rrg binary produced).
pub(super) fn fnv1a_hex(data: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")[..6].to_string()
}

/// Normalize file text into lines — rrg's
/// `normalize_lines`, mirrored for the same reason
/// as the hash: strip a leading BOM, unify CRLF
/// and lone CR to LF, split (a trailing newline
/// creates no phantom line; empty text is no
/// lines). Section line ranges from rrg and the
/// snapshot's lines must be one coordinate system,
/// so the rule must be rrg's, not a near miss.
pub(super) fn normalize_lines(text: &str) -> Vec<String> {
    let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);
    let owned;
    let unified: &str = if stripped.contains('\r') {
        owned = stripped.replace("\r\n", "\n").replace('\r', "\n");
        &owned
    } else {
        stripped
    };
    unified.lines().map(|l| l.to_string()).collect()
}

/// One document snapshot: the turn's whole world.
/// `lines` is the content every fetch serves;
/// `tree` is the (possibly empty) rrg structure
/// over those lines, from which the context
/// products (outline, folded view) are rendered;
/// `sections` is the flat entry list NEED section
/// fetches resolve against. (The snapshot's
/// content hash lives in `SnapshotParts` at build
/// time, where the contract check consumes it.)
pub(super) struct SnapshotDoc {
    /// Display name for the context message's
    /// `File:` line (the `--file` path as given,
    /// or `piped input`).
    pub(super) name: String,
    /// The view's header row and the folded
    /// policy's file reference: the file's base
    /// name, or `piped input`.
    pub(super) header: String,
    /// Language id for the context message and its
    /// fences (rrg's `lang` when structure was
    /// used; the file extension, or `text`, when
    /// not).
    pub(super) lang: String,
    pub(super) tree: Vec<RrgSection>,
    pub(super) lines: Vec<String>,
    pub(super) sections: Vec<gev_ai::retrieval::SectionEntry>,
}

impl SnapshotDoc {
    /// The stdin document: the piped bytes are the
    /// snapshot. No path, no extension, no
    /// structure (contract C5).
pub(super)     fn from_piped(text: &str) -> SnapshotDoc {
        SnapshotDoc {
            name: "piped input".to_string(),
            header: "piped input".to_string(),
            lang: "text".to_string(),
            tree: Vec::new(),
            lines: normalize_lines(text),
            sections: Vec::new(),
        }
    }

    /// The whole document as a context target:
    /// the CLI's only target (no cursor exists in
    /// CLI form, so no section target is
    /// fabricated; the NEED loop is how a section
    /// gets asked for).
    fn whole_target(&self) -> gev_ai::context::Target {
        let source = self.lines.join("\n");
        let end = self.lines.len().max(1);
        gev_ai::context::Target {
            title: self.name.clone(),
            breadcrumb: self.name.clone(),
            start_line: 1,
            end_line: end,
            source: source.clone(),
            gap: false,
            selection: false,
            blocks: vec![gev_ai::context::TargetBlock {
                start_line: 1,
                end_line: end,
                source,
            }],
            container: None,
        }
    }

    /// The folded view of the snapshot, in the
    /// editor's `ai_view_text` shape for a fresh
    /// session (contract C9): the header row, then
    /// in source order the root lines (lines no
    /// top-level section covers, rendered
    /// `    {n}  {text}`) interleaved with the
    /// TOP-LEVEL section headers
    /// (`    {start}-{end}  {title}`). Nothing is
    /// expanded — the CLI has no expansion state,
    /// mirroring an editor session whose expansion
    /// set is empty — so no section body and no
    /// nested header appears; NEED is how deeper
    /// content is reached.
pub(super)     fn view_text(&self) -> String {
        let mut covered = vec![false; self.lines.len() + 2];
        for s in &self.tree {
            for n in s.start_line..=s.end_line {
                if let Some(slot) = covered.get_mut(n) {
                    *slot = true;
                }
            }
        }
        let mut events: Vec<(usize, String)> = Vec::new();
        for (i, line) in self.lines.iter().enumerate() {
            let n = i + 1;
            if !covered[n] {
                events.push((n, format!("    {n}  {line}")));
            }
        }
        for s in &self.tree {
            events.push((
                s.start_line,
                format!(
                    "    {}-{}  {}",
                    s.start_line,
                    s.end_line,
                    rrg_section_title(s)
                ),
            ));
        }
        events.sort_by_key(|(n, _)| *n);
        let mut out = self.header.clone();
        out.push('\n');
        for (_, text) in events {
            out.push_str(&text);
            out.push('\n');
        }
        out
    }

    /// The first user message of a document turn,
    /// assembled by gev-ai's shared builders under
    /// the configured context policy — the same
    /// assembly the editor's document turns use
    /// (contract C9): View sends the folded view
    /// alone; Folded adds the document as a
    /// reference only, in the editor's file-target
    /// wording, with nothing attached; Full sends
    /// the complete outline plus the target's
    /// source, the CLI's target being the document
    /// itself. The document reaches the model only
    /// inside this framing (contract C10).
pub(super)     fn context_message(
        &self,
        policy: gev_ai::client::ContextPolicy,
        question: &str,
    ) -> String {
        use gev_ai::client::ContextPolicy;
        match policy {
            ContextPolicy::View => gev_ai::context::view_context_message(
                &self.name,
                &self.lang,
                &self.view_text(),
                question,
            ),
            ContextPolicy::Folded => gev_ai::context::folded_context_message(
                &self.name,
                &self.lang,
                &self.view_text(),
                &format!(
                    "{} (the whole file, {} lines) — reference only: \
                     no source is attached",
                    self.header,
                    self.lines.len()
                ),
                &[],
                question,
            ),
            ContextPolicy::Full => gev_ai::context::context_message(
                &self.name,
                &self.lang,
                &render_outline_text(&self.tree),
                &self.whole_target(),
                question,
            ),
        }
    }
}

impl HostDocument for SnapshotDoc {
    fn source_lines(&self) -> &[String] {
        &self.lines
    }

    fn section_entries(&self) -> Vec<gev_ai::retrieval::SectionEntry> {
        self.sections.clone()
    }

    /// Find over the snapshot: the 0-based index of
    /// every match of `term`, one entry per
    /// occurrence (a line matching three times
    /// appears three times) — the trait's spelling,
    /// served from the snapshot's lines, never from
    /// a subprocess re-read (contract C5).
    fn find_match_lines(&self, term: &str) -> Vec<usize> {
        find_snapshot_lines(&self.lines, term)
    }
}

pub(super) fn find_snapshot_lines(lines: &[String], term: &str) -> Vec<usize> {
    if term.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        out.extend(std::iter::repeat_n(index, line.matches(term).count()));
    }
    out
}

/// One section of rrg's JSON outline, as gev reads
/// it (contract C3): the fields gev needs, nothing
/// else.
pub(super) struct RrgSection {
    pub(super) description: String,
    pub(super) kind: String,
    pub(super) start_line: usize,
    pub(super) end_line: usize,
    pub(super) children: Vec<RrgSection>,
}

/// rrg's JSON outline for one file (contract C3).
pub(super) struct RrgOutline {
    pub(super) hash: String,
    pub(super) lang: String,
    pub(super) total_lines: usize,
    pub(super) sections: Vec<RrgSection>,
}

fn parse_rrg_section(value: &serde_json::Value) -> Option<RrgSection> {
    let children = value
        .get("children")?
        .as_array()?
        .iter()
        .map(parse_rrg_section)
        .collect::<Option<Vec<_>>>()?;
    Some(RrgSection {
        description: value.get("description")?.as_str()?.to_string(),
        kind: value.get("kind")?.as_str()?.to_string(),
        start_line: value.get("start_line")?.as_u64()? as usize,
        end_line: value.get("end_line")?.as_u64()? as usize,
        children,
    })
}

/// Parse the one JSON object rrg prints for a
/// single file. Any missing needed field is a
/// contract miss — `None`, which the caller treats
/// as no-structure (contract C7), never a guess.
pub(super) fn parse_rrg_outline(stdout: &[u8]) -> Option<RrgOutline> {
    let text = std::str::from_utf8(stdout).ok()?;
    let line = text.lines().find(|l| !l.trim().is_empty())?;
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let sections = value
        .get("sections")?
        .as_array()?
        .iter()
        .map(parse_rrg_section)
        .collect::<Option<Vec<_>>>()?;
    Some(RrgOutline {
        hash: value.get("hash")?.as_str()?.to_string(),
        lang: value.get("lang")?.as_str()?.to_string(),
        total_lines: value.get("total_lines")?.as_u64()? as usize,
        sections,
    })
}

/// The outcome of the contract's one invocation,
/// split into the failure classes of contract C7:
/// the outline itself, an execution failure (rrg
/// could not be spawned or exited non-zero), or
/// malformed output (exit 0, but the payload does
/// not parse as the contract shape).
enum RrgOutcome {
    Outline(RrgOutline),
    ExecFailed,
    Malformed,
}

/// The contract's one invocation (C2):
/// `rrg --json -d 32 <snapshot-path>`, argv array,
/// stdin null, stdout captured. The path is the
/// snapshot temp file (C4), never the user's live
/// file.
#[cfg(windows)]
fn run_rrg_process(
    rrg: &Path,
    snapshot_path: &Path,
) -> std::io::Result<std::process::Output> {
    use gev_ai::launch::{launch, Console, Environment, LaunchSpec, Stdio};
    use std::ffi::OsString;

    let child = launch(LaunchSpec {
        program: rrg.to_path_buf(),
        args: vec![
            OsString::from("--json"),
            OsString::from("-d"),
            OsString::from("32"),
            snapshot_path.as_os_str().to_os_string(),
        ],
        env: Environment::Inherit,
        cwd: None,
        stdin: Stdio::Null,
        stdout: Stdio::Pipe,
        stderr: Stdio::Pipe,
        console: Console::Hidden,
    })?;
    child.wait_with_output()
}

#[cfg(not(windows))]
fn run_rrg_process(
    rrg: &Path,
    snapshot_path: &Path,
) -> std::io::Result<std::process::Output> {
    let mut command = Command::new(rrg);
    command
        .args(["--json", "-d", "32"])
        .arg(snapshot_path)
        .stdin(Stdio::null())
        // SE2-H3b-M-R1: output() configured these implicitly;
        // spawn() inherits unless told, which leaked rrg's
        // stdout/stderr into the CLI's own and captured nothing.
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SE2-H3b-M (macOS): the shared host launch gate covers the
    // spawn only — std's internal pipe creation for the captured
    // stdout/stderr is part of the spawn on macOS — and is
    // released before the wait drains the output. This replaces
    // Command::output(), which would have held any gate across
    // the child's whole execution. Linux needs no gate (atomic
    // CLOEXEC creation).
    let child = {
        #[cfg(target_os = "macos")]
        let _launch_gate = gev_ai::spawn_gate::acquire();
        command.spawn()?
    };
    child.wait_with_output()
}

fn run_rrg_outline(rrg: &Path, snapshot_path: &Path) -> RrgOutcome {
    let Ok(rrg) = std::path::absolute(rrg) else {
        return RrgOutcome::ExecFailed;
    };
    let output = match run_rrg_process(&rrg, snapshot_path) {
        Ok(output) => output,
        Err(_) => return RrgOutcome::ExecFailed,
    };
    if !output.status.success() {
        return RrgOutcome::ExecFailed;
    }
    match parse_rrg_outline(&output.stdout) {
        Some(outline) => RrgOutcome::Outline(outline),
        None => RrgOutcome::Malformed,
    }
}

/// A section's display title: its description,
/// falling back to its kind when the description
/// is empty — the editor's `section_title` rule,
/// so gev's outline text and breadcrumbs spell
/// sections the way the editor does.
fn rrg_section_title(section: &RrgSection) -> String {
    let d = section.description.trim();
    if d.is_empty() {
        section.kind.trim().to_string()
    } else {
        d.to_string()
    }
}

/// The folded outline text, in the editor's
/// `outline_context` format: one line per section,
/// four spaces, two more per depth, then
/// `{start}-{end}  {title}`. No `>>>` marker — the
/// CLI's target is the whole document.
pub(super) fn render_outline_text(sections: &[RrgSection]) -> String {
    fn walk(out: &mut String, sections: &[RrgSection], depth: usize) {
        for s in sections {
            out.push_str("    ");
            for _ in 0..depth {
                out.push_str("  ");
            }
            out.push_str(&format!(
                "{}-{}  {}\n",
                s.start_line,
                s.end_line,
                rrg_section_title(s)
            ));
            walk(out, &s.children, depth + 1);
        }
    }
    let mut out = String::new();
    walk(&mut out, sections, 0);
    out
}

/// The flat section entries for NEED section
/// fetches: breadcrumb paths (titles joined with
/// ` > `, no file name — the retrieval protocol's
/// spelling) with line ranges, in tree order.
pub(super) fn flatten_section_entries(
    sections: &[RrgSection],
) -> Vec<gev_ai::retrieval::SectionEntry> {
    fn walk(
        out: &mut Vec<gev_ai::retrieval::SectionEntry>,
        sections: &[RrgSection],
        crumbs: &mut Vec<String>,
    ) {
        for s in sections {
            crumbs.push(rrg_section_title(s));
            out.push(gev_ai::retrieval::SectionEntry {
                path: crumbs.join(" > "),
                start_line: s.start_line,
                end_line: s.end_line,
            });
            walk(out, &s.children, crumbs);
            crumbs.pop();
        }
    }
    let mut out = Vec::new();
    walk(&mut out, sections, &mut Vec::new());
    out
}

/// The verified parts of one snapshot read: the
/// normalized lines every fetch serves, and the
/// content hash that identifies them.
pub(super) struct SnapshotParts {
    lines: Vec<String>,
    hash: String,
}

/// Read a `--file` document's bytes into snapshot
/// parts, applying the text rules: NUL bytes or
/// invalid UTF-8 mean this is not a text document
/// a question can be asked about — a named
/// failure, exit 1, before any resolution or
/// network use.
fn snapshot_parts(path_str: &str, bytes: &[u8]) -> Result<SnapshotParts, i32> {
    if bytes.contains(&0) {
        eprintln!(
            "gev: the file {path_str} looks like a binary file (it contains \
             NUL bytes) — nothing was sent."
        );
        return Err(1);
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        eprintln!(
            "gev: the file {path_str} is not a text file (not valid \
             UTF-8) — nothing was sent."
        );
        return Err(1);
    };
    Ok(SnapshotParts {
        lines: normalize_lines(text),
        hash: fnv1a_hex(bytes),
    })
}

fn read_file_bytes(path_str: &str) -> Result<Vec<u8>, i32> {
    match std::fs::read(Path::new(path_str)) {
        Ok(bytes) => Ok(bytes),
        Err(e) => {
            eprintln!(
                "gev: the file {path_str} could not be read: {e} — nothing \
                 was sent."
            );
            Err(1)
        }
    }
}

/// The base name a document's view header and
/// folded reference use (the editor's file-name
/// rule); the name itself when it has no file
/// component.
fn base_name(name: &str) -> String {
    Path::new(name)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string())
}

/// A plain document over snapshot parts: the whole
/// text, no structure, the extension (or `text`)
/// as the language.
fn plain_doc(name: &str, lang: &str, parts: &SnapshotParts) -> SnapshotDoc {
    SnapshotDoc {
        name: name.to_string(),
        header: base_name(name),
        lang: lang.to_string(),
        tree: Vec::new(),
        lines: parts.lines.clone(),
        sections: Vec::new(),
    }
}

/// A structural document: rrg's snapshot-verified
/// outline over the snapshot's lines.
fn structural_doc(name: &str, parts: &SnapshotParts, outline: RrgOutline) -> SnapshotDoc {
    let sections = flatten_section_entries(&outline.sections);
    SnapshotDoc {
        name: name.to_string(),
        header: base_name(name),
        lang: outline.lang.clone(),
        tree: outline.sections,
        lines: parts.lines.clone(),
        sections,
    }
}

/// The invocation-private snapshot file rrg is
/// invoked on (contract C4): the captured bytes
/// under a unique runtime-temp name carrying the
/// source extension (so rrg's language detection
/// sees the same name shape as the live file's),
/// deleted on drop — every exit path cleans up.
/// Allocation lives under the centralized
/// `~/.gev/tmp/gev/runtime/` purpose (or the
/// `GEV_TMP_DIR` scratch root).
type SnapshotTemp = gev_ai::temp::RuntimeFile;

fn write_snapshot_temp(bytes: &[u8], ext: Option<&str>) -> Option<SnapshotTemp> {
    gev_ai::temp::RuntimeFile::create("gev-snapshot", ext, bytes).ok()
}

/// Build the `--file` document (contract C4–C7):
/// capture the snapshot bytes with ONE read, and
/// for a source file (extension in the
/// outline-supported set) run rrg against the
/// captured bytes via the snapshot temp file.
/// rrg's reported hash/total_lines must match the
/// snapshot's — proof it read what it was handed.
/// The three rrg failure classes each degrade to
/// the plain document with their own stderr note
/// (C7); the only hard failures are an unreadable
/// or non-text file, before any of this.
pub(super) fn build_file_document(path_str: &str) -> Result<SnapshotDoc, i32> {
    let path = Path::new(path_str);
    let bytes = read_file_bytes(path_str)?;
    let parts = snapshot_parts(path_str, &bytes)?;
    let ext_raw = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_string());
    let ext = ext_raw.as_deref().map(|e| e.to_ascii_lowercase());
    let lang = ext.clone().unwrap_or_else(|| "text".to_string());
    let is_source = ext
        .as_deref()
        .is_some_and(|e| KNOWN_EXTENSIONS.contains(&e));
    if !is_source {
        return Ok(plain_doc(path_str, &lang, &parts));
    }
    let Some(rrg) = locate_rrg() else {
        eprintln!(
            "gev: note: rrg was not found beside gev or on PATH, so \
             structural retrieval is unavailable for {path_str}; asking \
             with the document alone."
        );
        return Ok(plain_doc(path_str, &lang, &parts));
    };
    let Some(temp) = write_snapshot_temp(&bytes, ext_raw.as_deref()) else {
        eprintln!(
            "gev: note: rrg could not produce an outline for {path_str} \
             (it failed to run or exited with an error), so structural \
             retrieval is unavailable; asking with the document alone."
        );
        return Ok(plain_doc(path_str, &lang, &parts));
    };
    match run_rrg_outline(&rrg, temp.path()) {
        RrgOutcome::Outline(outline)
            if outline.hash == parts.hash
                && outline.total_lines == parts.lines.len() =>
        {
            Ok(structural_doc(path_str, &parts, outline))
        }
        RrgOutcome::Outline(_) | RrgOutcome::Malformed => {
            eprintln!(
                "gev: note: rrg's outline for {path_str} could not be \
                 understood, so structural retrieval is unavailable; \
                 asking with the document alone."
            );
            Ok(plain_doc(path_str, &lang, &parts))
        }
        RrgOutcome::ExecFailed => {
            eprintln!(
                "gev: note: rrg could not produce an outline for \
                 {path_str} (it failed to run or exited with an error), \
                 so structural retrieval is unavailable; asking with the \
                 document alone."
            );
            Ok(plain_doc(path_str, &lang, &parts))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_temp_uses_runtime_root_and_cleans_up_on_drop() {
        let temp = write_snapshot_temp(b"fn a() {}\n", Some("rs")).expect("snapshot writes");
        let path = temp.path().to_path_buf();
        let root = gev_ai::temp::runtime_root().expect("runtime root resolves in tests");
        assert!(path.starts_with(&root), "{path:?} not under {root:?}");
        assert!(
            root.ends_with(Path::new("gev").join("runtime")),
            "runtime root belongs to gev/runtime: {root:?}"
        );
        assert!(path.to_string_lossy().ends_with(".rs"));
        assert_eq!(std::fs::read(&path).unwrap(), b"fn a() {}\n");
        drop(temp);
        assert!(!path.exists(), "snapshot temp file is removed on drop");
    }
}
