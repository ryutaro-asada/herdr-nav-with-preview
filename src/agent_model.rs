//! Resolves the model an agent pane is running. herdr does not report it, so
//! it is read from the agent's own session files or launch arguments:
//! - claude: last `"model"` in `<config>/projects/<dir>/<session>.jsonl`
//! - kiro: `modelId` in `~/.kiro/sessions/*/<resume-id>/session.json`
//! - others: `--model X` / `--model=X` / `-m X` in the foreground argv

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const CHUNK: u64 = 64 * 1024;

/// Model for a Claude Code session, from its transcript.
pub fn claude_model(session_id: &str, cwd: Option<&str>) -> Option<String> {
    let projects = claude_config_dir()?.join("projects");
    let file = format!("{session_id}.jsonl");
    // The pane's cwd may have moved since the session started, so fall back
    // to scanning every project dir.
    let path = cwd
        .map(|c| projects.join(encode_project_dir(c)).join(&file))
        .filter(|p| p.is_file())
        .or_else(|| {
            fs::read_dir(&projects)
                .ok()?
                .flatten()
                .map(|e| e.path().join(&file))
                .find(|p| p.is_file())
        })?;
    last_model_in_file(&path)
}

fn claude_config_dir() -> Option<PathBuf> {
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        Some(dir) => Some(PathBuf::from(dir)),
        None => home_dir().map(|h| h.join(".claude")),
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Claude Code's project dir name: every non-alphanumeric char becomes `-`.
pub fn encode_project_dir(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Last model named in a JSONL transcript. Reads backwards in 64KB chunks
/// because transcripts grow to many MB.
pub fn last_model_in_file(path: &Path) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let mut end = f.metadata().ok()?.len();
    // Head of the previously read chunk, so a match split across the chunk
    // boundary is still found.
    let mut carry: Vec<u8> = Vec::new();
    while end > 0 {
        let start = end.saturating_sub(CHUNK);
        let mut buf = vec![0u8; (end - start) as usize];
        f.seek(SeekFrom::Start(start)).ok()?;
        f.read_exact(&mut buf).ok()?;
        let chunk_len = buf.len();
        buf.extend_from_slice(&carry);
        if let Some(m) = last_model_in(&buf) {
            return Some(m);
        }
        carry = buf[..chunk_len.min(256)].to_vec();
        end = start;
    }
    None
}

/// Last `"model":"X"` value in `buf`, skipping `<synthetic>` placeholders.
fn last_model_in(buf: &[u8]) -> Option<String> {
    const KEY: &[u8] = b"\"model\":\"";
    let mut end = buf.len();
    while let Some(i) = rfind(&buf[..end], KEY) {
        let rest = &buf[i + KEY.len()..];
        if let Some(close) = rest.iter().position(|&b| b == b'"') {
            let value = String::from_utf8_lossy(&rest[..close]);
            if !value.is_empty() && value != "<synthetic>" {
                return Some(value.into_owned());
            }
        }
        end = i;
    }
    None
}

fn rfind(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if hay.len() < needle.len() {
        return None;
    }
    (0..=hay.len() - needle.len())
        .rev()
        .find(|&i| &hay[i..i + needle.len()] == needle)
}

/// Value of `--model X`, `--model=X` or `-m X` in a command line.
pub fn model_from_argv(argv: &[String]) -> Option<String> {
    flag_value(argv, &["--model", "-m"])
}

fn flag_value(argv: &[String], names: &[&str]) -> Option<String> {
    let mut it = argv.iter();
    while let Some(arg) = it.next() {
        for name in names {
            if arg == name {
                return it.next().cloned();
            }
            if let Some(v) = arg.strip_prefix(name).and_then(|r| r.strip_prefix('=')) {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// Model for a kiro-cli pane: the resumed session's `modelId`, else `--model`.
pub fn kiro_model(argv: &[String]) -> Option<String> {
    flag_value(argv, &["--resume-id"])
        .and_then(|id| kiro_session_model(&id))
        .or_else(|| model_from_argv(argv))
}

fn kiro_session_model(session_id: &str) -> Option<String> {
    let sessions = home_dir()?.join(".kiro").join("sessions");
    fs::read_dir(sessions)
        .ok()?
        .flatten()
        .map(|e| e.path().join(session_id).join("session.json"))
        .find_map(|p| fs::read_to_string(p).ok())
        .and_then(|json| kiro_model_from_session_json(&json))
}

pub fn kiro_model_from_session_json(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    v.get("modelId")?
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Shorten a model id for the tree row (`claude-opus-5-5` -> `opus-5-5`).
pub fn short_model(model: &str) -> &str {
    model.strip_prefix("claude-").unwrap_or(model)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    fn temp_file(name: &str, content: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("herdr-nav-model-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        File::create(&path).unwrap().write_all(content).unwrap();
        path
    }

    #[test]
    fn encodes_project_dir() {
        assert_eq!(
            encode_project_dir("/Users/asaryu/job/tmp1/sptv-video"),
            "-Users-asaryu-job-tmp1-sptv-video"
        );
        assert_eq!(encode_project_dir("/a/.b_c"), "-a--b-c");
    }

    #[test]
    fn last_model_skips_synthetic() {
        let jsonl = concat!(
            r#"{"type":"assistant","message":{"model":"claude-sonnet-5-5","content":[]}}"#,
            "\n",
            r#"{"type":"assistant","message":{"model":"claude-opus-5-5","content":[]}}"#,
            "\n",
            r#"{"type":"assistant","message":{"model":"<synthetic>","content":[]}}"#,
            "\n",
            r#"{"type":"user","message":{"content":"say \"model\":\"fake\""}}"#,
            "\n",
        );
        assert_eq!(
            last_model_in(jsonl.as_bytes()).as_deref(),
            Some("claude-opus-5-5")
        );
        assert_eq!(last_model_in(b"{}"), None);
    }

    #[test]
    fn last_model_in_file_reads_past_chunks() {
        // The model line sits before 200KB of filler and straddles a chunk
        // boundary, so it is only found by walking back across chunks.
        let line = br#"{"message":{"model":"claude-opus-5-5"}}"#;
        let filler = vec![b'x'; 3 * CHUNK as usize - 10];
        let mut content = b"{\"model\":\"claude-haiku-5-5\"}\n".to_vec();
        content.extend_from_slice(line);
        content.extend_from_slice(&filler);
        let path = temp_file("chunks.jsonl", &content);
        assert_eq!(
            last_model_in_file(&path).as_deref(),
            Some("claude-opus-5-5")
        );

        let empty = temp_file("empty.jsonl", b"");
        assert_eq!(last_model_in_file(&empty), None);
    }

    #[test]
    fn parses_model_flags() {
        assert_eq!(
            model_from_argv(&args("codex --model gpt-5")).as_deref(),
            Some("gpt-5")
        );
        assert_eq!(
            model_from_argv(&args("gemini --model=gemini-3-pro")).as_deref(),
            Some("gemini-3-pro")
        );
        assert_eq!(model_from_argv(&args("codex -m o4")).as_deref(), Some("o4"));
        assert_eq!(model_from_argv(&args("codex --modelx y")), None);
        assert_eq!(model_from_argv(&args("codex --model")), None);
        assert_eq!(model_from_argv(&args("codex")), None);
    }

    #[test]
    fn kiro_falls_back_to_model_flag() {
        assert_eq!(
            kiro_model(&args("kiro-cli chat --v3 --model claude-opus-5.5")).as_deref(),
            Some("claude-opus-5.5")
        );
        assert_eq!(kiro_model(&args("kiro-cli chat")), None);
    }

    #[test]
    fn parses_kiro_session_json() {
        let json =
            r#"{"schemaVersion":1,"id":"sess_x","modelId":"claude-opus-5.5","effortLevel":"high"}"#;
        assert_eq!(
            kiro_model_from_session_json(json).as_deref(),
            Some("claude-opus-5.5")
        );
        assert_eq!(kiro_model_from_session_json(r#"{"modelId":""}"#), None);
        assert_eq!(kiro_model_from_session_json("{}"), None);
        assert_eq!(kiro_model_from_session_json("nope"), None);
    }

    #[test]
    fn shortens_claude_prefix() {
        assert_eq!(short_model("claude-opus-5-5"), "opus-5-5");
        assert_eq!(short_model("gpt-5"), "gpt-5");
    }
}
