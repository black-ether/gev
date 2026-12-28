//! Lazy context-window detection for a session with no declared
//! `[[models]]` entry. Runs on a worker thread beside round 1 and never
//! blocks the first answer. Parses the provider's `/models` metadata
//! (context_length, max_model_len, top_provider.context_length), and for
//! Ollama endpoints also `/api/show` (trained) and `/api/ps` (loaded);
//! the effective window is the minimum of every known value.

use std::time::Duration;

use crate::client::{parse_models, AiConfig, AuthMethod};

fn origin(base_url: &str) -> String {
    let trimmed = base_url.trim_end_matches('/');
    if let Some(pos) = trimmed.find("://") {
        let after = &trimmed[pos + 3..];
        let end = after
            .find('/')
            .map(|i| pos + 3 + i)
            .unwrap_or(trimmed.len());
        trimmed[..end].to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_ollama_endpoint(cfg: &AiConfig) -> bool {
    if cfg.provider_name.eq_ignore_ascii_case("Ollama") {
        return true;
    }
    let host = origin(&cfg.base_url);
    host.ends_with(":11434") || host.contains("ollama")
}

struct Http {
    stored_auth: bool,
    key: Option<String>,
}

impl Http {
    fn request(
        &self,
        url: &str,
        json_body: Option<&serde_json::Value>,
    ) -> Result<String, String> {
        let agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(15)))
            .http_status_as_error(false)
            .max_redirects(if self.stored_auth { 0 } else { 10 })
            .build()
            .new_agent();
        let auth = self
            .key
            .as_ref()
            .filter(|_| url.contains("/models") || !url.contains("/api/"))
            .map(|key| format!("Bearer {key}"));
        if let Some(body) = json_body {
            let body = serde_json::to_vec(body).unwrap_or_default();
            let mut req = agent
                .post(url)
                .header("Content-Type", "application/json");
            if let Some(auth) = &auth {
                req = req.header("Authorization", auth);
            }
            let mut resp = req
                .send(body)
                .map_err(|e| format!("request failed: {e}"))?;
            let status = resp.status().as_u16();
            let text = resp.body_mut().read_to_string().unwrap_or_default();
            if !(200..300).contains(&status) {
                return Err(format!("HTTP {status}"));
            }
            return Ok(text);
        }
        let mut req = agent
            .get(url)
            .header("HTTP-Referer", "https://github.com/black-ether/gev")
            .header("X-Title", "gev");
        if let Some(auth) = &auth {
            req = req.header("Authorization", auth);
        }
        let mut resp = req.call().map_err(|e| format!("request failed: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp.body_mut().read_to_string().unwrap_or_default();
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}"));
        }
        Ok(text)
    }
}

fn positive(value: Option<&serde_json::Value>) -> Option<u64> {
    value.and_then(|v| v.as_u64()).filter(|n| *n > 0)
}

fn show_context(value: &serde_json::Value) -> Option<u64> {
    if let Some(info) = value.get("model_info").and_then(|v| v.as_object()) {
        for (key, entry) in info {
            if (key == "context_length" || key.ends_with(".context_length"))
                && positive(Some(entry)).is_some()
            {
                return positive(Some(entry));
            }
        }
    }
    positive(value.get("context_length"))
}

fn ps_context(value: &serde_json::Value, model: &str) -> Option<u64> {
    let models = value.get("models")?.as_array()?;
    for entry in models {
        let names = [
            entry.get("name").and_then(|v| v.as_str()),
            entry.get("model").and_then(|v| v.as_str()),
        ];
        let matches = names.into_iter().flatten().any(|name| {
            name == model
                || name == format!("{model}:latest")
                || model == format!("{name}:latest")
        });
        if !matches {
            continue;
        }
        if let Some(window) = positive(entry.get("context_length")) {
            return Some(window);
        }
        if let Some(window) = entry
            .pointer("/options/num_ctx")
            .and_then(|v| positive(Some(v)))
        {
            return Some(window);
        }
        if let Some(info) = entry.get("model_info").and_then(|v| v.as_object()) {
            for (key, value) in info {
                if (key == "context_length" || key.ends_with(".context_length"))
                    && positive(Some(value)).is_some()
                {
                    return positive(Some(value));
                }
            }
        }
    }
    None
}

fn find_model_window(body: &str, model: &str) -> Result<Option<u64>, String> {
    let models = parse_models(body)?;
    Ok(models
        .into_iter()
        .find(|entry| entry.id == model)
        .and_then(|entry| entry.context_length)
        .filter(|n| *n > 0))
}

/// Detect the context window for `cfg.model` without blocking the chat
/// request. Returns the minimum of every known value; absent fields or
/// fetch failures are errors (callers keep the window inactive and note
/// once).
pub fn detect_context_window(cfg: &AiConfig, key: Option<&str>) -> Result<u64, String> {
    let stored_auth = cfg.auth == AuthMethod::Stored;
    let http = Http {
        stored_auth,
        key: key.map(str::to_string),
    };
    let base = cfg.base_url.trim_end_matches('/');
    let models_url = format!("{base}/models");
    let mut known: Vec<u64> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    match http.request(&models_url, None) {
        Ok(body) => match find_model_window(&body, &cfg.model) {
            Ok(Some(window)) => known.push(window),
            Ok(None) => errors.push(format!("no context length reported for model '{}'", cfg.model)),
            Err(reason) => errors.push(reason),
        },
        Err(reason) => errors.push(format!("/models: {reason}")),
    }
    if is_ollama_endpoint(cfg) {
        let origin = origin(&cfg.base_url);
        let mut trained = None;
        let show_url = format!("{origin}/api/show");
        match http.request(
            &show_url,
            Some(&serde_json::json!({ "model": cfg.model })),
        ) {
            Ok(body) => match serde_json::from_str::<serde_json::Value>(&body) {
                Ok(value) => trained = show_context(&value),
                Err(e) => errors.push(format!("/api/show: invalid JSON ({e})")),
            },
            Err(reason) => errors.push(format!("/api/show: {reason}")),
        }
        if let Some(window) = trained {
            known.push(window);
        }
        let mut loaded = None;
        let ps_url = format!("{origin}/api/ps");
        match http.request(&ps_url, None) {
            Ok(body) => match serde_json::from_str::<serde_json::Value>(&body) {
                Ok(value) => loaded = ps_context(&value, &cfg.model),
                Err(e) => errors.push(format!("/api/ps: invalid JSON ({e})")),
            },
            Err(reason) => errors.push(format!("/api/ps: {reason}")),
        }
        if let Some(window) = loaded {
            known.push(window);
        }
    }
    if known.is_empty() {
        let reason = if errors.is_empty() {
            format!("no context length reported for model '{}'", cfg.model)
        } else {
            errors.join("; ")
        };
        return Err(reason);
    }
    Ok(*known.iter().min().unwrap_or(&known[0]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn stub(routes: Vec<(&'static str, u16, String)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen = paths.clone();
        std::thread::spawn(move || {
            for _ in 0..routes.len() {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let head_end = loop {
                    let Ok(n) = stream.read(&mut buf) else { return };
                    if n == 0 {
                        return;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
                let line = head.lines().next().unwrap_or_default().to_string();
                let content_length = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                let mut body = raw[head_end..].to_vec();
                while body.len() < content_length {
                    let Ok(n) = stream.read(&mut buf) else { return };
                    if n == 0 {
                        break;
                    }
                    body.extend_from_slice(&buf[..n]);
                }
                seen.lock().unwrap().push(line.clone());
                let path = line.split_whitespace().nth(1).unwrap_or_default();
                let (status, body) = routes
                    .iter()
                    .find(|(needle, _, _)| path.contains(needle))
                    .map(|(_, status, body)| (*status, body.clone()))
                    .unwrap_or((404, "{}".to_string()));
                let reason = if status == 200 { "OK" } else { "Error" };
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        format!("http://{addr}")
    }

    fn test_cfg(base: &str) -> AiConfig {
        let mut cfg = AiConfig::default();
        cfg.provider_name = "Fixture".into();
        cfg.base_url = format!("{base}/v1");
        cfg.model = "m".into();
        cfg.auth = AuthMethod::None;
        cfg.api_key_env.clear();
        cfg
    }

    #[test]
    fn origin_strips_path_and_trailing_slash() {
        assert_eq!(origin("http://localhost:11434/v1"), "http://localhost:11434");
        assert_eq!(origin("https://example.test/api/v1/"), "https://example.test");
    }

    #[test]
    fn show_and_ps_shapes_parse_context_lengths() {
        let show = serde_json::json!({
            "model_info": {"llama.context_length": 8192}
        });
        assert_eq!(show_context(&show), Some(8192));
        let ps = serde_json::json!({
            "models": [{"name": "llama3.2:latest", "context_length": 4096}]
        });
        assert_eq!(ps_context(&ps, "llama3.2"), Some(4096));
    }

    #[test]
    fn models_fields_parse_in_pinned_order() {
        for (body, expected) in [
            (r#"{"data":[{"id":"m","context_length":4096,"max_model_len":8192,"top_provider":{"context_length":16384}}]}"#, 4096),
            (r#"{"data":[{"id":"m","max_model_len":8192,"top_provider":{"context_length":16384}}]}"#, 8192),
            (r#"{"data":[{"id":"m","top_provider":{"context_length":16384}}]}"#, 16384),
        ] {
            let base = stub(vec![("/models", 200, body.to_string())]);
            assert_eq!(detect_context_window(&test_cfg(&base), None), Ok(expected), "{body}");
        }
    }

    #[test]
    fn absent_field_and_fetch_failure_are_errors() {
        let base = stub(vec![(
            "/models",
            200,
            r#"{"data":[{"id":"m"}]}"#.to_string(),
        )]);
        let err = detect_context_window(&test_cfg(&base), None).unwrap_err();
        assert!(err.contains("no context length"), "{err}");

        let base = stub(vec![("/models", 500, r#"{"error":"no"}"#.to_string())]);
        let err = detect_context_window(&test_cfg(&base), None).unwrap_err();
        assert!(err.contains("500"), "{err}");
    }

    #[test]
    fn ollama_uses_minimum_of_trained_and_loaded() {
        let base = stub(vec![
            ("/models", 200, r#"{"data":[{"id":"m"}]}"#.to_string()),
            (
                "/api/show",
                200,
                r#"{"model_info":{"llama.context_length":8192}}"#.to_string(),
            ),
            (
                "/api/ps",
                200,
                r#"{"models":[{"name":"m","context_length":4096}]}"#.to_string(),
            ),
        ]);
        let mut cfg = test_cfg(&base);
        cfg.provider_name = "Ollama".into();
        assert_eq!(detect_context_window(&cfg, None), Ok(4096));

        let base = stub(vec![
            ("/models", 200, r#"{"data":[{"id":"m"}]}"#.to_string()),
            (
                "/api/show",
                200,
                r#"{"model_info":{"llama.context_length":8192}}"#.to_string(),
            ),
            ("/api/ps", 200, r#"{"models":[]}"#.to_string()),
        ]);
        let mut cfg = test_cfg(&base);
        cfg.provider_name = "Ollama".into();
        assert_eq!(detect_context_window(&cfg, None), Ok(8192));
    }
}
