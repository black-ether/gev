use std::path::Path;

// ---- The path-like rejection (R3.2) --------------
//
// Local and pure: no config load, no network. A
// mistyped path must never become a paid API
// request, and there is no implicit editor routing
// for it to fall into instead.

/// File extensions the path-like guard recognises as
/// file paths, kept as a small local list in this
/// package (Jojo's A8a.1 note: gev does NOT take an
/// rrg dependency to share this list).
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
            let token = &tokens[0];
            let path_like = if token.chars().any(char::is_whitespace) {
                Path::new(token).is_file()
            } else {
                token_is_path_like(token)
            };
            if path_like {
                Some(token.clone())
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

// ---- The ask host --------------------------------
//
// The A6h second-host scenario with a real main:
// fresh checked slice load → the one snapshot
// assembly (merged_with_state / resolve_for_use)
// → the provider-driven credential classes → a
// Session over an empty document, driven to the
// end of the turn, rendering only the committed
// Final answer.

// ---- Document snapshots (A8f) --------------------
//
// A document turn serves ONE snapshot: the bytes
// gev read at invocation start. The original path
// is never read again — every context product is
// built from the snapshot in-process, so a file
// changing on disk mid-turn cannot leak into the
// turn. The CLI `--file` path is plain text: it
// never invokes rrg or builds a structural outline.
// gev links no part of rrg for any of this.

/// Normalize file text into lines: strip a leading
/// BOM, unify CRLF and lone CR to LF, split (a
/// trailing newline creates no phantom line; empty
/// text is no lines).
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
/// `lines` is the snapshotted source content; the
/// view and context products are rendered from it
/// in-process as plain text.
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
    /// fences: the file extension, or `text`.
    pub(super) lang: String,
    pub(super) lines: Vec<String>,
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
            lines: normalize_lines(text),
        }
    }

    /// The whole document as a context target:
    /// the CLI's only target (no cursor exists in
    /// CLI form, so no section target is
    /// fabricated).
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

    /// The plain document view: the header row, then
    /// every line in source order numbered
    /// `    {n}  {text}`.
pub(super)     fn view_text(&self) -> String {
        let mut out = self.header.clone();
        out.push('\n');
        for (i, line) in self.lines.iter().enumerate() {
            let n = i + 1;
            out.push_str(&format!("    {n}  {line}\n"));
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
    /// an empty outline plus the target's source,
    /// the CLI's target being the document itself,
    /// since CLI documents carry no structural
    /// outline. The document reaches the model only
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
                "",
                &self.whole_target(),
                question,
            ),
        }
    }
}

/// Read a `--file` document's bytes into snapshot
/// lines, applying the text rules: NUL bytes or
/// invalid UTF-8 mean this is not a text document
/// a question can be asked about — a named
/// failure, exit 1, before any resolution or
/// network use.
fn snapshot_lines(path_str: &str, bytes: &[u8]) -> Result<Vec<String>, i32> {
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
    Ok(normalize_lines(text))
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

/// A plain document over snapshot lines: the whole
/// text, no structure, the extension (or `text`)
/// as the language.
fn plain_doc(name: &str, lang: &str, lines: Vec<String>) -> SnapshotDoc {
    SnapshotDoc {
        name: name.to_string(),
        header: base_name(name),
        lang: lang.to_string(),
        lines,
    }
}

/// Build the `--file` document: capture the snapshot
/// bytes with ONE read and serve them as a
/// plain-text document, with the file extension (or
/// `text`) as the language. The CLI never invokes
/// rrg or builds a structural outline; the only hard
/// failures are an unreadable or non-text file.
pub(super) fn build_file_document(path_str: &str) -> Result<SnapshotDoc, i32> {
    let path = Path::new(path_str);
    let bytes = read_file_bytes(path_str)?;
    let lines = snapshot_lines(path_str, &bytes)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    let lang = ext.unwrap_or_else(|| "text".to_string());
    Ok(plain_doc(path_str, &lang, lines))
}
