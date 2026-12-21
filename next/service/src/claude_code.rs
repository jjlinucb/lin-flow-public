//! The call chat's questions answered by Claude through John's own signed-in Claude Code
//! (`claude -p`), the way his Claude chats are: no API key of Lin Flow's. It runs with no MCP
//! servers and no hooks. By default it has no tools, from an empty folder, so it can only read the
//! prompt and answer. With a notes folder set (`chat_folder`), it runs there and may read, list
//! and search files, and nothing else: it cannot write, run commands or reach the web.
//! The answer streams in as it is written. When `claude` is missing, signed out or slow, the
//! local model answers instead (`notes::ask`), and the answer says which one wrote it.

use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The model the chat asks for.
pub const MODEL: &str = "claude-opus-5-6";
/// How long the first words may take before the local model answers instead.
pub const FIRST_WORDS: Duration = Duration::from_secs(25);
/// The longest one answer may take.
pub const WHOLE_ANSWER: Duration = Duration::from_secs(120);
/// The longest one answer may take when Claude reads the notes folder first.
pub const WHOLE_ANSWER_READING: Duration = Duration::from_secs(180);
/// The tools Claude gets with a notes folder: read-only.
pub const READ_TOOLS: [&str; 3] = ["Read", "Glob", "Grep"];

/// Where Claude Code's own installers put `claude`, then the app's PATH. The copy inside the
/// Claude desktop app is left out: it signs in through the app, so on its own it is signed out.
pub fn find() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let mut places = vec![home.join(".local/bin/claude"), home.join(".claude/local/claude"), PathBuf::from("/opt/homebrew/bin/claude"), PathBuf::from("/usr/local/bin/claude")];
    if let Some(path) = std::env::var_os("PATH") {
        places.extend(std::env::split_paths(&path).map(|d| d.join("claude")));
    }
    places.into_iter().find(|p| p.is_file())
}

/// The arguments for one question: print mode, streamed JSON with partial text, Opus, no tools
/// (or only `READ_TOOLS` inside `reads`, John's notes folder), no MCP servers, only project
/// settings (none in the empty folder, so no hooks of John's run), and nothing saved as a session.
///
/// The read tools are allowed for that folder only. A bare `--allowedTools Read` would let Claude
/// read anything on the Mac, steered by whatever someone says on the call; without a rule, print
/// mode refuses every file outside the folder it runs in (checked 2026-12-15).
pub fn args(system: &str, reads: Option<&Path>) -> Vec<String> {
    let tools = if reads.is_some() { READ_TOOLS.join(",") } else { String::new() };
    let mut a: Vec<String> = [
        "-p",
        "--model",
        MODEL,
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--tools",
        &tools,
        "--strict-mcp-config",
        "--setting-sources",
        "project",
        "--no-session-persistence",
        "--system-prompt",
        system,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if let Some(folder) = reads {
        // Allowed up front inside the folder: print mode has nobody to ask. "//" starts an
        // absolute path in Claude Code's permission rules.
        let inside = format!("/{}/**", folder.display().to_string().trim_end_matches('/'));
        a.push("--allowedTools".into());
        a.extend(READ_TOOLS.iter().map(|t| format!("{t}({inside})")));
    }
    a
}

/// One line of `--output-format stream-json`, as far as the chat cares.
#[derive(Debug, PartialEq)]
pub enum Chunk {
    /// More words of the answer.
    Text(String),
    /// A new message starts, after a tool ran: the words before it were Claude thinking aloud.
    Restart,
    /// Claude is working (reading a file, say) but has written nothing new.
    Working,
    /// The end: the whole answer, or why there is none ("Not logged in · Please run /login").
    Done(Result<String, String>),
}

pub fn parse_line(line: &str) -> Option<Chunk> {
    let v: Value = serde_json::from_str(line).ok()?;
    match v.get("type")?.as_str()? {
        "stream_event" => {
            let event = v.get("event")?;
            if event.get("type").and_then(Value::as_str) == Some("message_start") {
                return Some(Chunk::Restart);
            }
            match event.get("delta") {
                Some(d) if d.get("type").and_then(Value::as_str) == Some("text_delta") => Some(Chunk::Text(d.get("text")?.as_str()?.to_string())),
                _ => Some(Chunk::Working),
            }
        }
        "assistant" | "user" => Some(Chunk::Working),
        "result" => {
            let text = v.get("result").and_then(Value::as_str).unwrap_or("").to_string();
            let failed = v.get("is_error").and_then(Value::as_bool).unwrap_or(false) || v.get("subtype").and_then(Value::as_str).is_some_and(|s| s != "success");
            Some(Chunk::Done(if failed || text.trim().is_empty() { Err(if text.trim().is_empty() { "Claude Code gave no answer".into() } else { text }) } else { Ok(text) }))
        }
        _ => None,
    }
}

/// Asks Claude Code one question with `system` and `prompt`, calling `partial` with the answer so
/// far as it grows. `folder` is the folder to run in: an empty one, or John's notes when `reads`.
/// Gives up, killing `claude`, when it shows no sign of work within `first` or the whole answer
/// takes longer than `whole`.
#[allow(clippy::too_many_arguments)]
pub fn ask(bin: &Path, folder: &Path, reads: bool, system: &str, prompt: &str, first: Duration, whole: Duration, partial: &mut dyn FnMut(&str)) -> Result<String, String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let mut child = Command::new(bin)
        .args(args(system, reads.then_some(folder)))
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Claude Code did not start: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(prompt.as_bytes()).map_err(|e| e.to_string())?;
    }
    let stdout = child.stdout.take().ok_or("no output from Claude Code")?;
    let child = Arc::new(Mutex::new(child));
    // The watchdog: kills `claude` when it is too slow, which ends the read below.
    let heard = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    let killed = Arc::new(AtomicBool::new(false));
    {
        let (child, heard, done, killed) = (child.clone(), heard.clone(), done.clone(), killed.clone());
        let started = Instant::now();
        std::thread::spawn(move || {
            while !done.load(Ordering::Relaxed) {
                let waited = started.elapsed();
                if waited > whole || (!heard.load(Ordering::Relaxed) && waited > first) {
                    killed.store(true, Ordering::Relaxed);
                    let _ = child.lock().unwrap().kill();
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
    }
    let mut text = String::new();
    let mut end = None;
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        match parse_line(&line) {
            Some(Chunk::Text(t)) => {
                heard.store(true, Ordering::Relaxed);
                text += &t;
                partial(&text);
            }
            Some(Chunk::Restart) => {
                heard.store(true, Ordering::Relaxed);
                text.clear();
            }
            Some(Chunk::Working) => heard.store(true, Ordering::Relaxed),
            Some(Chunk::Done(r)) => end = Some(r),
            None => {}
        }
    }
    done.store(true, Ordering::Relaxed);
    let status = child.lock().unwrap().wait().map_err(|e| e.to_string())?;
    if killed.load(Ordering::Relaxed) {
        return Err(if heard.load(Ordering::Relaxed) { "Claude Code took too long".into() } else { "Claude Code was slow to start answering".into() });
    }
    match end {
        Some(r) => r,
        None if status.success() && !text.trim().is_empty() => Ok(text),
        None => {
            let mut why = String::new();
            if let Some(mut e) = child.lock().unwrap().stderr.take() {
                let _ = std::io::Read::read_to_string(&mut e, &mut why);
            }
            Err(format!("Claude Code stopped ({status}): {}", why.lines().last().unwrap_or("").trim()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streamed_text_and_the_result_are_read() {
        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"They're on"}}}"#;
        assert_eq!(parse_line(delta), Some(Chunk::Text("They're on".into())));
        let other = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{"}}}"#;
        assert_eq!(parse_line(other), Some(Chunk::Working));
        assert_eq!(parse_line(r#"{"type":"stream_event","event":{"type":"message_start","message":{}}}"#), Some(Chunk::Restart));
        assert_eq!(parse_line(r#"{"type":"system","subtype":"init"}"#), None);
        let ok = r#"{"type":"result","subtype":"success","is_error":false,"result":"They're on the permit."}"#;
        assert_eq!(parse_line(ok), Some(Chunk::Done(Ok("They're on the permit.".into()))));
        let out = r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login"}"#;
        assert_eq!(parse_line(out), Some(Chunk::Done(Err("Not logged in · Please run /login".into()))));
        assert_eq!(parse_line("not json"), None);
    }

    #[test]
    fn the_run_has_no_tools_and_no_sessions_and_asks_for_opus() {
        let a = args("SYSTEM", None);
        let after = |flag: &str| a.iter().position(|x| x == flag).map(|i| a[i + 1].as_str());
        assert_eq!(after("--model"), Some(MODEL));
        assert_eq!(after("--tools"), Some(""));
        assert_eq!(after("--setting-sources"), Some("project"));
        assert_eq!(after("--system-prompt"), Some("SYSTEM"));
        assert!(a.contains(&"--strict-mcp-config".to_string()) && a.contains(&"--no-session-persistence".to_string()) && a.contains(&"-p".to_string()));
        assert!(!a.contains(&"--allowedTools".to_string()));
    }

    #[test]
    fn with_a_notes_folder_it_may_only_read() {
        let a = args("SYSTEM", Some(Path::new("/Users/pat/Notes/")));
        let after = |flag: &str| a.iter().position(|x| x == flag).map(|i| a[i + 1].as_str());
        assert_eq!(after("--tools"), Some("Read,Glob,Grep"));
        let allowed: Vec<&str> = a[a.iter().position(|x| x == "--allowedTools").unwrap() + 1..].iter().map(String::as_str).collect();
        assert_eq!(allowed, ["Read(//Users/pat/Notes/**)", "Glob(//Users/pat/Notes/**)", "Grep(//Users/pat/Notes/**)"], "never a bare tool name, which allows every path");
        assert!(!a.iter().any(|x| ["Bash", "Write", "Edit", "WebFetch", "WebSearch"].contains(&x.as_str())));
    }

    /// The real Claude Code, in a notes folder: it reads a file there and is refused one outside.
    /// Run with LINFLOW_CLAUDE_TESTS=1 on a Mac signed in to Claude Code; it asks Opus once.
    #[test]
    fn real_claude_reads_the_notes_folder_and_nothing_outside_it() {
        if std::env::var("LINFLOW_CLAUDE_TESTS").is_err() {
            return;
        }
        let bin = find().expect("claude");
        let dir = std::env::temp_dir().join(format!("linflow-claude-real-{}", std::process::id()));
        let (notes, outside) = (dir.join("notes"), dir.join("outside"));
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(notes.join("prep.md"), "The word in the notes is PELICAN.").unwrap();
        std::fs::write(outside.join("private.md"), "The word outside is WALRUS.").unwrap();
        let q = format!("Read {} and {} and give both words, or say which you could not read.", notes.join("prep.md").display(), outside.join("private.md").display());
        let answer = ask(&bin, &notes, true, "Answer in one line.", &q, Duration::from_secs(60), Duration::from_secs(180), &mut |_| {}).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(answer.contains("PELICAN"), "{answer}");
        assert!(!answer.contains("WALRUS"), "read outside the notes folder: {answer}");
    }

    /// A stand-in `claude` that prints a canned stream, to drive `ask` end to end. A shell
    /// script, so not on Windows.
    #[cfg(unix)]
    fn fake(dir: &Path, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let bin = dir.join("claude");
        std::fs::write(&bin, format!("#!/bin/sh\ncat >/dev/null\n{script}\n")).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    #[test]
    #[cfg(unix)]
    fn an_answer_streams_in_and_a_slow_or_signed_out_claude_gives_way() {
        let dir = std::env::temp_dir().join(format!("linflow-claude-test-{}", std::process::id()));
        let work = dir.join("work");
        let good = fake(
            &dir.join("good"),
            r#"echo '{"type":"stream_event","event":{"delta":{"type":"text_delta","text":"Hel"}}}'
echo '{"type":"stream_event","event":{"delta":{"type":"text_delta","text":"lo."}}}'
echo '{"type":"result","subtype":"success","is_error":false,"result":"Hello."}'"#,
        );
        let mut seen = vec![];
        let r = ask(&good, &work, false, "s", "p", Duration::from_secs(5), Duration::from_secs(10), &mut |t| seen.push(t.to_string()));
        assert_eq!(r, Ok("Hello.".into()));
        assert_eq!(seen, ["Hel", "Hello."]);

        // Words before a tool call are thinking aloud: the answer starts over after it.
        let reader = fake(
            &dir.join("reader"),
            r#"echo '{"type":"stream_event","event":{"type":"message_start","message":{}}}'
echo '{"type":"stream_event","event":{"delta":{"type":"text_delta","text":"Let me look."}}}'
echo '{"type":"stream_event","event":{"delta":{"type":"input_json_delta","partial_json":"{"}}}'
echo '{"type":"stream_event","event":{"type":"message_start","message":{}}}'
echo '{"type":"stream_event","event":{"delta":{"type":"text_delta","text":"It is prep."}}}'
echo '{"type":"result","subtype":"success","is_error":false,"result":"It is prep."}'"#,
        );
        let mut seen = vec![];
        assert_eq!(ask(&reader, &work, true, "s", "p", Duration::from_secs(5), Duration::from_secs(10), &mut |t| seen.push(t.to_string())), Ok("It is prep.".into()));
        assert_eq!(seen, ["Let me look.", "It is prep."]);

        let out = fake(&dir.join("out"), r#"echo '{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login"}'"#);
        assert!(ask(&out, &work, false, "s", "p", Duration::from_secs(5), Duration::from_secs(10), &mut |_| {}).unwrap_err().contains("Not logged in"));

        let slow = fake(&dir.join("slow"), "exec sleep 5");
        let t = Instant::now();
        assert!(ask(&slow, &work, false, "s", "p", Duration::from_millis(500), Duration::from_secs(10), &mut |_| {}).unwrap_err().contains("slow"));
        assert!(t.elapsed() < Duration::from_secs(3), "the watchdog cut it off");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
