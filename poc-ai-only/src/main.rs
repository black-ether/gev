//! poc-ai-only — DISPOSABLE one-shot AI question client.
//!
//! Reuses gev's OpenRouter transport shape (`tui/src/ai.rs`):
//! the `ureq` + rustls streaming chat-completions client, the
//! `ai.toml` provider-config format, and the key read from the
//! environment variable the config names at send time.
//!
//! Deliberately no rrg, no Tree-sitter, no Syntect, no TUI.
//! One prompt in, one streamed answer out, then exit.

use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

const DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";
const DEFAULT_MODEL: &str = "google/gemma-4-31b-it:free";
const DEFAULT_KEY_ENV: &str = "OPENROUTER_API_KEY";

/// One provider, as written in `ai.toml` (`[[providers]]` or the
/// v1 flat fields). Only the fields the transport needs.
#[derive(Debug, serde::Deserialize)]
struct ProviderFile {
    name: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    api_key_env: Option<String>,
}

#[derive(Debug, Default, serde::Deserialize)]
struct AiFile {
    base_url: Option<String>,
    model: Option<String>,
    api_key_env: Option<String>,
    provider: Option<String>,
    providers: Option<Vec<ProviderFile>>,
}

#[derive(Debug, Clone)]
struct Config {
    provider_name: String,
    base_url: String,
    model: String,
    api_key_env: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            provider_name: "OpenRouter".to_string(),
            base_url: DEFAULT_BASE_URL.to_string(),
            model: DEFAULT_MODEL.to_string(),
            api_key_env: DEFAULT_KEY_ENV.to_string(),
        }
    }
}

impl Config {
    /// Parse `ai.toml` text the way gev does: the v1 flat fields
    /// synthesise the first provider; `[[providers]]` entries
    /// follow; an empty/malformed file falls back to defaults.
    fn from_toml_str(text: &str) -> Config {
        let Ok(file) = toml::from_str::<AiFile>(text) else {
            return Config::default();
        };
        // Prefer the named provider, else the first list entry,
        // else the flat fields, else defaults.
        let mut cfg = Config::default();
        if let Some(list) = &file.providers {
            let pick = file
                .provider
                .as_deref()
                .and_then(|want| {
                    list.iter().find(|p| {
                        p.name.as_deref().map(str::trim) == Some(want.trim())
                    })
                })
                .or_else(|| list.first());
            if let Some(p) = pick {
                if let Some(n) = &p.name {
                    if !n.trim().is_empty() {
                        cfg.provider_name = n.trim().to_string();
                    }
                }
                if let Some(u) = &p.base_url {
                    if !u.trim().is_empty() {
                        cfg.base_url = u.trim().trim_end_matches('/').to_string();
                    }
                }
                if let Some(m) = &p.model {
                    if !m.trim().is_empty() {
                        cfg.model = m.trim().to_string();
                    }
                }
                if let Some(e) = &p.api_key_env {
                    cfg.api_key_env = e.trim().to_string();
                }
                return cfg;
            }
        }
        if let Some(u) = &file.base_url {
            if !u.trim().is_empty() {
                cfg.base_url = u.trim().trim_end_matches('/').to_string();
            }
        }
        if let Some(m) = &file.model {
            if !m.trim().is_empty() {
                cfg.model = m.trim().to_string();
            }
        }
        if let Some(e) = &file.api_key_env {
            cfg.api_key_env = e.trim().to_string();
        }
        cfg
    }

    /// Resolve config: `--config <path>`, else `$GEV_AI_CONFIG`,
    /// else `ai.toml` in the current directory, else defaults.
    fn resolve(config_path: Option<&str>) -> Config {
        let path = config_path
            .map(str::to_string)
            .or_else(|| std::env::var("GEV_AI_CONFIG").ok())
            .or_else(|| {
                let p = std::path::Path::new("ai.toml");
                if p.is_file() {
                    Some("ai.toml".to_string())
                } else {
                    None
                }
            });
        let Some(path) = path else {
            return Config::default();
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => Config::from_toml_str(&text),
            Err(_) => Config::default(),
        }
    }
}

/// The request body, byte-identical in shape to gev's
/// `build_request_body`: model, messages, stream, usage.
fn build_request_body(cfg: &Config, prompt: &str) -> Vec<u8> {
    let body = serde_json::json!({
        "model": cfg.model,
        "messages": [{ "role": "user", "content": prompt }],
        "stream": true,
        "usage": { "include": true },
        "stream_options": { "include_usage": true },
    });
    serde_json::to_vec(&body).unwrap_or_default()
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut config_path: Option<String> = None;
    let mut base_url: Option<String> = None;
    let mut model: Option<String> = None;
    let mut prompt_parts: Vec<String> = Vec::new();
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--config" => {
                i += 1;
                config_path = argv.get(i).cloned();
            }
            "--base-url" => {
                i += 1;
                base_url = argv.get(i).cloned();
            }
            "--model" => {
                i += 1;
                model = argv.get(i).cloned();
            }
            "--help" | "-h" => {
                eprintln!(
                    "usage: poc-ai-only [--config <ai.toml>] [--base-url <url>] [--model <slug>] <prompt...>"
                );
                std::process::exit(0);
            }
            other => prompt_parts.push(other.to_string()),
        }
        i += 1;
    }
    if prompt_parts.is_empty() {
        eprintln!("poc-ai-only: a prompt is required");
        eprintln!("usage: poc-ai-only [--config <ai.toml>] [--base-url <url>] [--model <slug>] <prompt...>");
        std::process::exit(2);
    }
    let prompt = prompt_parts.join(" ");
    let mut cfg = Config::resolve(config_path.as_deref());
    if let Some(u) = base_url {
        cfg.base_url = u.trim_end_matches('/').to_string();
    }
    if let Some(m) = model {
        cfg.model = m;
    }
    let key = if cfg.api_key_env.is_empty() {
        None
    } else {
        std::env::var(&cfg.api_key_env).ok().filter(|k| !k.is_empty())
    };
    if key.is_none() && cfg.base_url.contains("openrouter.ai") {
        eprintln!(
            "poc-ai-only: no API key — set {} (or pass --base-url for a local mock)",
            cfg.api_key_env
        );
        std::process::exit(1);
    }
    match run(&cfg, key.as_deref(), &prompt) {
        Ok(()) => {}
        Err(e) => {
            eprintln!("poc-ai-only: {e}");
            std::process::exit(1);
        }
    }
}

/// One streaming chat-completions request, mirroring gev's
/// `run_stream`: POST, read SSE `data:` lines, print content
/// deltas as they arrive, report usage at the end.
fn run(cfg: &Config, key: Option<&str>, prompt: &str) -> Result<(), String> {
    let url = format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'));
    let body = build_request_body(cfg, prompt);
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(600)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut req = agent
        .post(&url)
        .header("Content-Type", "application/json")
        .header("HTTP-Referer", "https://github.com/black-ether/rrg")
        .header("X-Title", "gev");
    if let Some(key) = key {
        req = req.header("Authorization", &format!("Bearer {key}"));
    }
    let mut resp = req
        .send(body)
        .map_err(|e| format!("transport error: {e}"))?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let text = resp.body_mut().read_to_string().unwrap_or_default();
        return Err(format!("HTTP {status}: {text}"));
    }
    let mut usage: Option<(u64, u64)> = None;
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let reader = resp.into_body().into_reader();
    for line in BufReader::new(reader).lines() {
        let line = line.map_err(|e| format!("stream broke: {e}"))?;
        let Some(data) = line.strip_prefix("data:") else {
            continue; // SSE comments / keepalives
        };
        let data = data.trim();
        if data == "[DONE]" || data.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else {
            continue; // a malformed chunk must not kill the stream
        };
        if let Some(err) = v.get("error") {
            let msg = err
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("provider error");
            return Err(format!("provider error: {msg}"));
        }
        if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
            let p = u.get("prompt_tokens").and_then(|t| t.as_u64());
            let c = u.get("completion_tokens").and_then(|t| t.as_u64());
            if let (Some(p), Some(c)) = (p, c) {
                usage = Some((p, c));
            }
        }
        if let Some(delta) = v.pointer("/choices/0/delta/content").and_then(|d| d.as_str()) {
            if !delta.is_empty() {
                let _ = out.write_all(delta.as_bytes());
                let _ = out.flush();
            }
        }
    }
    let _ = writeln!(out);
    if let Some((p, c)) = usage {
        eprintln!("usage: prompt={p} completion={c}");
    }
    Ok(())
}
