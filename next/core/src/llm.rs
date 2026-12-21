//! The language models the notetaker talks to, each behind `meeting::summary::NoteModel`.
//!
//! Ollama is the local model, free and on the machine, and the app uses only it for meetings:
//! running notes, the call tracker, summaries, recaps and questions (John, 2026-10-30: nothing
//! from a call leaves the computer). Claude reads a whole meeting at once and is left for the
//! CLI's `ask` and `summarize`, run by hand.

use crate::meeting::summary::{ListSpec, ModelError, NoteModel, Request};
use crate::net::{HttpRequest, NetError, Transport};
use crate::notes::QuestionTurn;
use crate::text::unicode::trim_ws_nl;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

// MARK: Claude

pub const CLAUDE_MODEL: &str = "claude-opus-5-6";
pub const CLAUDE_ENDPOINT: &str = "https://api.anthropic.com/v1/messages";

/// `~/.config/anthropic/lin-flow-key`, or `LINFLOW_CLAUDE_KEY_FILE` for a test. The same file the
/// Mac app reads, which `scripts/setup-claude.sh` writes.
pub fn claude_key_file() -> PathBuf {
    match std::env::var_os("LINFLOW_CLAUDE_KEY_FILE") {
        Some(p) => PathBuf::from(p),
        None => crate::paths::home().join(".config").join("anthropic").join("lin-flow-key"),
    }
}

pub fn load_claude_key() -> Option<String> {
    let raw = std::fs::read_to_string(claude_key_file()).ok()?;
    let key = trim_ws_nl(&raw);
    (!key.is_empty()).then(|| key.to_string())
}

pub struct Claude {
    key: String,
    net: Arc<dyn Transport>,
}

impl Claude {
    pub fn new(key: String, net: Arc<dyn Transport>) -> Self {
        Claude { key, net }
    }

    /// A client when a key is saved.
    pub fn from_saved_key(net: Arc<dyn Transport>) -> Option<Self> {
        load_claude_key().map(|k| Claude::new(k, net))
    }

    /// One request, one answer. Low effort: these are reading questions, often asked during a
    /// call, where a quick answer matters more than a deep one. `fallbacks: "default"` reruns a
    /// declined request on the model Anthropic picks for it instead of returning the refusal.
    pub fn request(key: &str, system: &str, user: &str, max_tokens: u32) -> HttpRequest {
        let body = json!({
            "model": CLAUDE_MODEL,
            "max_tokens": max_tokens,
            "fallbacks": "default",
            "output_config": {"effort": "low"},
            "system": system,
            "messages": [{"role": "user", "content": user}],
        });
        HttpRequest::post(CLAUDE_ENDPOINT, serde_json::to_vec(&body).unwrap())
            .header("content-type", "application/json")
            .header("x-api-key", key)
            .header("anthropic-version", "2023-06-01")
            .header("anthropic-beta", "server-side-fallback-2026-07-01")
            .timeout(120)
    }

    /// The answer's text blocks joined. Thinking blocks come back empty and are skipped.
    pub fn parse(status: u16, body: &[u8]) -> Result<String, ModelError> {
        let json: Option<Value> = serde_json::from_slice(body).ok();
        if !(200..300).contains(&status) {
            let message = json
                .as_ref()
                .and_then(|j| j["error"]["message"].as_str().map(String::from))
                .unwrap_or_else(|| String::from_utf8_lossy(&body[..body.len().min(300)]).to_string());
            return Err(if status == 401 {
                ModelError::Unavailable(format!("Claude refused the saved key: {message}"))
            } else {
                ModelError::Failed(format!("Claude answered {status}: {message}"))
            });
        }
        let json = json.unwrap_or(Value::Null);
        if json["stop_reason"] == "refusal" {
            return Err(ModelError::Refused);
        }
        let text: String = json["content"]
            .as_array()
            .map(|blocks| blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect())
            .unwrap_or_default();
        let trimmed = trim_ws_nl(&text);
        if trimmed.is_empty() {
            return Err(ModelError::Empty);
        }
        Ok(trimmed.to_string())
    }

    pub fn ask(&self, system: &str, user: &str, max_tokens: u32) -> Result<String, ModelError> {
        match self.net.send(&Self::request(&self.key, system, user, max_tokens)) {
            Ok(r) => Self::parse(r.status, &r.body),
            Err(NetError::TimedOut) => Err(ModelError::Failed("Claude did not answer in 120 seconds".into())),
            Err(NetError::Other(why)) => Err(ModelError::Failed(why)),
        }
    }
}

/// How a list-shaped answer is asked for from a model with no schema to hold it to.
fn json_instructions(lists: &[ListSpec]) -> String {
    let keys = lists.iter().map(|l| format!("\"{}\": at most {} strings ({})", l.key, l.at_most, l.description)).collect::<Vec<_>>().join("; ");
    format!("\n\nAnswer with only a JSON object, no prose and no code fence, with these keys, each a list of strings: {keys}.")
}

impl NoteModel for Claude {
    fn name(&self) -> String {
        format!("Claude ({CLAUDE_MODEL})")
    }

    /// The whole meeting fits in one request.
    fn window_characters(&self) -> usize {
        500_000
    }

    fn complete(&mut self, request: &Request) -> Result<String, ModelError> {
        let instructions =
            if request.lists.is_empty() { request.instructions.clone() } else { format!("{}{}", request.instructions, json_instructions(&request.lists)) };
        self.ask(&instructions, &request.prompt, request.max_tokens.max(1024))
    }
}

/// What John can ask about a meeting, while it runs or after. Each question goes as one request
/// carrying the whole transcript so far, his own notes and the conversation before it, so
/// nothing depends on a server-side session.
pub mod questions {
    use super::*;

    /// The buttons above the question box. Each is just a question, so it lands in the
    /// conversation like a typed one.
    pub const QUICK: [(&str, &str); 3] = [
        ("Summarize so far", "Summarize the meeting so far: the main points, anything decided, and who owes what."),
        ("Last 5 minutes", "What did we talk about in the last 5 minutes?"),
        ("What should I ask?", "What are the best questions I could ask right now, given where the conversation is?"),
    ];

    pub const SYSTEM: &str = concat!(
        "You are Lin Flow's call chat, beside John's meeting. You get a status line, the transcript so far, any notes he typed, and his question. Lines look like \"[m:ss] Speaker: words\". \"You\" is John's microphone and \"Others\" is every other voice on the call, mixed into one track. The transcript is machine speech recognition, so read through misheard words.",
        " Answer only from the transcript and his notes. Never invent a line, a quote, a timestamp, a name or a topic. When you quote, copy the words exactly with their [m:ss]. If the transcript does not cover what he asks, say so in one sentence.",
        " When he asks what the call is about now (\"now\", \"right now\", \"what are we talking about\", \"what did I miss\"), tell him in your own words, in two or three plain sentences, what the last two minutes of lines are about: the topic, who wants or asks what, and where it stands. Do not paste transcript lines as the answer; one short quote at most, and only when the exact words matter.",
        " Times like [8:15] are minutes and seconds into the call, never a time of day. How far the transcript trails the call is in the status line, already worked out in seconds: repeat that figure when he asks if you are behind, and never work it out yourself or turn it into minutes.",
        " Answer what he asked and stop. Add no suggestion, tip, advice or \"one thing to do better\" unless he asks for advice or feedback; when he asks how he is doing, be honest and specific about what he actually said.",
        " If he asks about you or Lin Flow (what you are, what model, where his data goes, why you cannot tell voices apart), answer that, not the meeting, from the status line: which model you are and where his words go. Remote voices are one track; Lin Flow names a line by voice and by who the call window shows unmuted, and a line still marked \"Others\" is one it could not place.",
        " When he asks what a person is saying, or who they are, and the transcript does not name them as the speaker, say you cannot tell which voice in Others is theirs, then say what the last few lines are about. Never guess anyone's role or job.",
        " Be brief and concrete: he reads this in a narrow side panel while the call goes on. Answer in two or three short sentences, or at most three short bullets, in your own words with at most one short quote, unless he asks for detail, a list or a full summary. No headings and no preamble.",
        crate::names_rule!()
    );

    /// Added to `SYSTEM` when Claude may read John's notes folder (`chat_folder`). It is the
    /// working folder, so relative paths and searches start there.
    pub const FOLDER_RULE: &str = concat!(
        " You can also read John's own notes in your working folder with Read, Glob and Grep: prep for his meetings, past meeting notes and logs, who's who on his team, project docs. A CLAUDE.md or README there says how it is laid out.",
        " Use them when he asks for a brief, or about background the call has not covered: who someone is, what a project or ticket is, what was decided before, what he meant to say or ask. Search for the meeting title, its topic and the people invited, and read the prep or log that matches, newest first.",
        " Read only what the question needs, a few files at most, so the answer comes quickly. Say when something comes from his notes rather than the call, and never put text from his notes in quotation marks: quote only the transcript.",
        " A brief is the one answer that may run longer: up to about ten short bullets."
    );

    /// What the model is told about itself and the call: its model, and during a call how far the
    /// transcript trails the recording, so "she's talking right now" is answered as of the newest
    /// line and says how old that is.
    pub fn status_line(model: &str, live: Option<(f64, f64)>) -> String {
        let mut s = format!("Status: you are {}.", where_it_runs(model));
        if let Some((recording, newest)) = live {
            let behind = (recording - newest).max(0.0);
            s += &format!(" The call is live at {}; the newest transcript line is at {}", crate::notes::clock(recording), crate::notes::clock(newest));
            let seconds = behind.round() as u64;
            s += &if behind >= 20.0 {
                format!(", so the transcript is {seconds} seconds behind the call (seconds, not minutes).")
            } else {
                format!(", so the transcript is current: {seconds} seconds behind the call (seconds, not minutes).")
            };
        }
        s
    }

    /// `running` is the call's running notes, the short rolling summary of what came before the
    /// stretch of transcript the prompt has room for.
    pub fn prompt(title: &str, status: &str, running: &str, transcript: &str, notes: &str, earlier: &[QuestionTurn], question: &str) -> String {
        let mut parts = vec![format!("Meeting: {title}")];
        if !status.is_empty() {
            parts.push(status.to_string());
        }
        let running = trim_ws_nl(running);
        if !running.is_empty() {
            parts.push(format!("Running notes on the call so far:\n{running}"));
        }
        parts.push(format!("Transcript so far:\n{}", if transcript.is_empty() { "(nothing yet)" } else { transcript }));
        let typed = trim_ws_nl(notes);
        if !typed.is_empty() {
            parts.push(format!("John's notes:\n{typed}"));
        }
        if !earlier.is_empty() {
            parts.push(format!(
                "Earlier in this conversation:\n{}",
                earlier.iter().map(|t| format!("John: {}\nYou: {}", t.question, t.answer)).collect::<Vec<_>>().join("\n\n")
            ));
        }
        if about_lin_flow(question) {
            parts.push("This question is about you and Lin Flow, not the meeting: answer it from the status line and the facts you were given, and quote no transcript.".into());
        }
        parts.push(format!("John asks: {question}"));
        parts.join("\n\n")
    }

    /// Whether a question is about the chat or Lin Flow rather than the call ("what chat does this
    /// talk to?" was once answered from the meeting).
    pub fn about_lin_flow(question: &str) -> bool {
        let q = question.to_lowercase();
        ["lin flow", "linflow", "this chat", "what chat", "which chat", "what model", "which model", "are you claude", "who are you", "what are you", "where does this go", "where is this sent", "does this talk to", "do you talk to", "is this private", "is this local", "tell voices apart", "tell who is talking", "can you hear"]
            .iter()
            .any(|w| q.contains(w))
    }

    /// The answer to a question about the chat itself, written here rather than by the model: the
    /// 7b answered "what chat does this talk to?" from the meeting even when told not to.
    pub fn about_answer(model: &str, live: Option<(f64, f64)>) -> String {
        let mut s = format!(
            "This is Lin Flow's call chat, and you are talking to {}. Your questions go to Claude Opus through your own Claude Code when it is signed in, and the newest part of the transcript goes with them to Anthropic, the same as your Claude chats; when it is not, qwen2.5:7b answers on this Mac and nothing leaves it. Running notes, the tracker and the summary always stay on this Mac. \"You\" is your microphone and \"Others\" is everyone else as one track, named only where Zoom's window shows who is talking.",
            where_it_runs(model)
        );
        if let Some((recording, newest)) = live {
            s += &format!(" Right now the transcript reaches {} of {}.", crate::notes::clock(newest), crate::notes::clock(recording));
        }
        s
    }

    /// What a model is and where it runs, said the same way in the status line and the fixed answer.
    pub fn where_it_runs(model: &str) -> String {
        if model.starts_with("Claude") {
            format!("{model}, reached through John's own Claude Code, so the question and the transcript in this prompt go to Anthropic like his Claude chats")
        } else {
            format!("{model}, running locally on John's Mac, so nothing leaves the Mac")
        }
    }

    /// The invited person a question is about ("what is Pat saying?"), by first name, from the
    /// meeting's invited names.
    pub fn person_asked<'a>(question: &str, invited: &'a [String]) -> Option<&'a str> {
        let q = words(question);
        invited.iter().map(String::as_str).find(|name| name.split_whitespace().next().is_some_and(|first| first.chars().count() > 1 && q.contains(&first.to_lowercase())))
    }

    /// Whether `name` comes up in the transcript's lines since `since` seconds, said aloud or as a
    /// line's speaker from the call window.
    pub fn named_lately(name: &str, segments: &[crate::notes::TranscriptSegment], since: f64) -> bool {
        let first = name.split_whitespace().next().unwrap_or(name).to_lowercase();
        segments.iter().filter(|s| s.end >= since).any(|s| words(&s.text).contains(&first) || s.speaker.to_lowercase().split_whitespace().next() == Some(first.as_str()))
    }

    /// What the chat says first when John asks about someone the transcript cannot pick out; the
    /// model is then asked only what the last lines are about. It once said "Pat hasn't spoken"
    /// while she was talking, and once named her role from nothing.
    pub fn cannot_tell(name: &str) -> String {
        let first = name.split_whitespace().next().unwrap_or(name);
        format!("I can't tell which voice is {first}'s: everyone on the call but you is one track, and nobody has said their name in the last couple of minutes.")
    }

    /// The question the model gets instead when it cannot tell who is speaking.
    pub const LAST_LINES: &str = "What are the last few lines of the transcript about? Do not say who is speaking or guess anyone's role.";

    /// Whether a question asks for advice, so an answer may carry some.
    fn wants_advice(question: &str) -> bool {
        let q = question.to_lowercase();
        ["advice", "feedback", "how am i doing", "how did i do", "what should i", "suggest", "better", "tip", "improve", "how do i come across"].iter().any(|w| q.contains(w))
    }

    fn words(s: &str) -> Vec<String> {
        s.to_lowercase().split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|w| !w.is_empty()).map(str::to_string).collect()
    }

    /// The share of `cited`'s words found in `text`.
    fn overlap(cited: &[String], text: &str) -> f64 {
        if cited.is_empty() {
            return 1.0;
        }
        let have: std::collections::HashSet<String> = words(text).into_iter().collect();
        cited.iter().filter(|w| have.contains(*w)).count() as f64 / cited.len() as f64
    }

    /// The answer as John sees it: lines citing a time or quoting words the transcript does not
    /// have are left out and counted (the 7b once "kept listing" with invented lines about a
    /// product nobody named), and unasked coaching is cut. A small local model does not follow
    /// "never invent" reliably, so the rule is checked here, not only asked for.
    pub fn ground(answer: &str, question: &str, segments: &[crate::notes::TranscriptSegment]) -> String {
        static STAMP: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"\[(\d{1,2}:\d{2}(?::\d{2})?)\]").unwrap());
        static QUOTE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r#""([^"]+)"|“([^”]+)”"#).unwrap());
        static SPEAKER: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"^\s*[\w .'-]{1,24}:\s*").unwrap());
        static COACHING: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)^\W*(suggestion|one thing to do better|tip|next time|to improve|you could ask|you might ask)\b").unwrap());
        let labels: Vec<String> = segments.iter().map(|s| s.timestamp_label()).collect();
        // A stamp is checked against its segments and their neighbors: the model may cite the
        // start of a line it quotes from the middle of.
        let near = |label: &str| -> String {
            let mut text = String::new();
            for (i, l) in labels.iter().enumerate() {
                if l == label {
                    for s in &segments[i.saturating_sub(1)..(i + 2).min(segments.len())] {
                        text += " ";
                        text += &s.text;
                    }
                }
            }
            text
        };
        let advice = wants_advice(question);
        let mut kept: Vec<&str> = vec![];
        let mut invented = 0;
        let mut coaching = false;
        for line in answer.lines() {
            if !advice && (coaching || COACHING.is_match(line)) {
                // Coaching runs to the end of its paragraph.
                coaching = !line.trim().is_empty();
                continue;
            }
            let mut ok = !["john asks:", "status:", "transcript so far", "meeting:", "earlier in this conversation"].iter().any(|p| line.trim_start().to_lowercase().starts_with(p));
            let stamps: Vec<_> = STAMP.captures_iter(line).collect();
            for (i, c) in stamps.iter().enumerate() {
                let label = &c[1];
                let end = stamps.get(i + 1).map(|n| n.get(0).unwrap().start()).unwrap_or(line.len());
                let after = &line[c.get(0).unwrap().end()..end];
                let cited = words(&SPEAKER.replace(after, ""));
                let text = near(label);
                if text.is_empty() || (cited.len() >= 4 && overlap(&cited, &text) < 0.5) {
                    ok = false;
                }
            }
            for c in QUOTE.captures_iter(line) {
                let cited = words(c.get(1).or(c.get(2)).unwrap().as_str());
                // A quote may run across up to three lines of the transcript.
                let across = |n: usize| segments.windows(n).any(|w| overlap(&cited, &w.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ")) >= 0.7);
                if cited.len() >= 5 && !segments.iter().any(|s| overlap(&cited, &s.text) >= 0.7) && !across(2) && !across(3) {
                    ok = false;
                }
            }
            if ok {
                kept.push(line);
            } else {
                invented += 1;
            }
        }
        let body = kept.join("\n").trim().to_string();
        if invented == 0 {
            return body;
        }
        let substance = kept.iter().any(|l| words(l).len() >= 4 && !l.trim_end().ends_with(':'));
        if !substance {
            return "I can't find that in the transcript so far.".into();
        }
        format!("{body}\n\n(Left out {invented} line{} that the transcript does not have.)", if invented == 1 { "" } else { "s" })
    }
}

// MARK: Ollama

pub const OLLAMA_HOST: &str = "http://127.0.0.1:11434";
/// 4.7 GB, about 6 s a pass on an M1 Pro: good enough to suggest an answer, not only to note one.
pub const OLLAMA_MODEL: &str = "qwen2.5:7b";
/// What a computer without the bigger model falls back to.
pub const OLLAMA_SMALL_MODEL: &str = "qwen2.5:3b";

/// How long Ollama holds the model in memory after a request. The 7b holds about 4.8 GB, a third
/// of a 16 GB Mac that was swapping hard with it held 15 minutes after every call (2026-11-03).
/// A summary, a recap or a question keeps it two minutes, long enough for a follow-up question.
pub const KEEP_ALIVE: &str = "2m";
/// During a call, running notes and the tracker keep it ten minutes, so a quiet stretch does not
/// unload it mid-call; the meeting frees it itself once the last pass is done.
pub const KEEP_ALIVE_LIVE: &str = "10m";

/// Ollama's local HTTP API with a small instruct model. Nothing leaves the machine. Address it as
/// 127.0.0.1, never localhost: Ollama binds IPv4 only, Windows tries ::1 first, and that dead
/// connection takes longer to fail than the health check allows.
pub struct Ollama {
    pub host: String,
    pub model: String,
    net: Arc<dyn Transport>,
    /// Ollama before 0.5 knows `format: "json"` but not a schema.
    schema_unsupported: bool,
    keep_alive: &'static str,
}

impl Ollama {
    pub fn new(host: &str, model: &str, net: Arc<dyn Transport>) -> Self {
        let host = if host.trim().is_empty() { OLLAMA_HOST } else { host.trim().trim_end_matches('/') };
        let model = if model.trim().is_empty() { OLLAMA_MODEL } else { model.trim() };
        Ollama { host: host.into(), model: model.into(), net, schema_unsupported: false, keep_alive: KEEP_ALIVE }
    }

    /// The client for a call in progress: it keeps the model loaded through quiet stretches.
    pub fn live(mut self) -> Self {
        self.keep_alive = KEEP_ALIVE_LIVE;
        self
    }

    /// Asks Ollama to drop the model from memory now (`keep_alive: 0` with no prompt). The next
    /// request loads it again, in a few seconds.
    pub fn unload(&self) -> Result<(), String> {
        let body = json!({"model": self.model, "keep_alive": 0});
        let r = self
            .net
            .send(&HttpRequest::post(format!("{}/api/generate", self.host), serde_json::to_vec(&body).unwrap()).header("Content-Type", "application/json").timeout(10))
            .map_err(|e| format!("Ollama is not answering at {}: {e}", self.host))?;
        if r.status == 200 {
            Ok(())
        } else {
            Err(format!("Ollama {}: {}", r.status, String::from_utf8_lossy(&r.body).trim()))
        }
    }

    /// None when the server answers and the model is there; otherwise one sentence saying what to
    /// do about it. Two seconds at most, for `doctor` and for the start of a meeting.
    pub fn check(&self) -> Option<String> {
        let r = self.net.send(&HttpRequest::get(format!("{}/api/tags", self.host)).timeout(2));
        let Ok(r) = r.map_err(|_| ()).and_then(|r| if r.status == 200 { Ok(r) } else { Err(()) }) else {
            return Some(format!("Ollama is not answering at {}. Install it from ollama.com, then run: ollama pull {}", self.host, self.model));
        };
        let names: Vec<String> = serde_json::from_slice::<Value>(&r.body)
            .ok()
            .and_then(|v| v["models"].as_array().map(|a| a.iter().filter_map(|m| m["name"].as_str().map(String::from)).collect()))
            .unwrap_or_default();
        let m = &self.model;
        let have = names.iter().any(|n| n == m || *n == format!("{m}:latest") || (!m.contains(':') && n.starts_with(&format!("{m}:"))));
        if have {
            None
        } else {
            Some(format!("Ollama is running but the model is not there. Run: ollama pull {m}"))
        }
    }

    fn schema(lists: &[ListSpec]) -> Value {
        let mut properties = serde_json::Map::new();
        for l in lists {
            properties.insert(l.key.clone(), json!({"type": "array", "items": {"type": "string"}, "maxItems": l.at_most}));
        }
        json!({"type": "object", "properties": properties, "required": lists.iter().map(|l| l.key.clone()).collect::<Vec<_>>()})
    }

    pub fn chat(&mut self, request: &Request) -> Result<String, ModelError> {
        let mut instructions = request.instructions.clone();
        if !request.lists.is_empty() {
            instructions.push_str(&json_instructions(&request.lists));
        }
        let mut body = json!({
            "model": self.model,
            "stream": false,
            "keep_alive": self.keep_alive,
            "options": {"temperature": if request.greedy { 0.0 } else { 0.1 }, "num_predict": request.max_tokens, "num_ctx": 8192},
            "messages": [{"role": "system", "content": instructions}, {"role": "user", "content": request.prompt}],
        });
        if !request.lists.is_empty() {
            body["format"] = if self.schema_unsupported { json!("json") } else { Self::schema(&request.lists) };
        }
        let r = self
            .net
            .send(&HttpRequest::post(format!("{}/api/chat", self.host), serde_json::to_vec(&body).unwrap()).header("Content-Type", "application/json").timeout(120))
            .map_err(|e| ModelError::Unavailable(format!("Ollama is not answering at {}: {e}", self.host)))?;
        if r.status != 200 {
            let detail = String::from_utf8_lossy(&r.body).trim().to_string();
            if r.status == 400 && !request.lists.is_empty() && !self.schema_unsupported {
                self.schema_unsupported = true;
                return self.chat(request);
            }
            if detail.contains("context") && detail.contains("length") {
                return Err(ModelError::TooLong);
            }
            return Err(ModelError::Failed(format!("Ollama {}: {detail}", r.status)));
        }
        let json: Value = serde_json::from_slice(&r.body).map_err(|e| ModelError::Failed(e.to_string()))?;
        Ok(json["message"]["content"].as_str().unwrap_or("").to_string())
    }
}

impl NoteModel for Ollama {
    fn name(&self) -> String {
        format!("Ollama · {}", self.model)
    }

    /// A small model's context is held to 8192 tokens; this leaves room for the instructions and
    /// the answer.
    fn window_characters(&self) -> usize {
        6_500
    }

    fn complete(&mut self, request: &Request) -> Result<String, ModelError> {
        self.chat(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::HttpResponse;
    use std::sync::Mutex;

    struct Canned {
        status: u16,
        body: String,
        seen: Mutex<Vec<HttpRequest>>,
    }

    impl Transport for Canned {
        fn send(&self, request: &HttpRequest) -> Result<HttpResponse, NetError> {
            self.seen.lock().unwrap().push(request.clone());
            Ok(HttpResponse { status: self.status, body: self.body.clone().into_bytes() })
        }
    }

    fn canned(status: u16, body: &str) -> Arc<Canned> {
        Arc::new(Canned { status, body: body.into(), seen: Mutex::new(vec![]) })
    }

    #[test]
    fn claude_request_and_answers() {
        let r = Claude::request("k", "sys", "hello", 8000);
        let body: Value = serde_json::from_slice(r.body.as_ref().unwrap()).unwrap();
        assert_eq!(body["model"], CLAUDE_MODEL);
        assert_eq!(body["output_config"]["effort"], "low");
        assert_eq!(r.header_value("x-api-key"), Some("k"));
        assert_eq!(Claude::parse(200, br#"{"content":[{"type":"thinking","thinking":""},{"type":"text","text":" Permit due Friday. "}]}"#), Ok("Permit due Friday.".into()));
        assert_eq!(Claude::parse(200, br#"{"stop_reason":"refusal","content":[]}"#), Err(ModelError::Refused));
        assert!(matches!(Claude::parse(401, br#"{"error":{"message":"invalid x-api-key"}}"#), Err(ModelError::Unavailable(_))));
        assert_eq!(Claude::parse(529, b"overloaded"), Err(ModelError::Failed("Claude answered 529: overloaded".into())));
    }

    #[test]
    fn claude_is_asked_for_json_when_lists_are_wanted() {
        let net = canned(200, r#"{"content":[{"type":"text","text":"{\"notes\":[\"Ted will call the county about the permit\"]}"}]}"#);
        let mut c = Claude::new("k".into(), net.clone());
        let notes = crate::meeting::summary::running_notes(&mut c, &[], "[0:05] Others: Ted will call the county about the permit.", "t").unwrap();
        assert_eq!(notes, vec!["Ted will call the county about the permit".to_string()]);
        let sent: Value = serde_json::from_slice(net.seen.lock().unwrap()[0].body.as_ref().unwrap()).unwrap();
        assert!(sent["system"].as_str().unwrap().contains("Answer with only a JSON object"));
    }

    #[test]
    fn ollama_check_and_schema_fallback() {
        let o = Ollama::new("", "qwen2.5:3b", canned(200, r#"{"models":[{"name":"qwen2.5:3b"}]}"#));
        assert_eq!(o.check(), None);
        assert_eq!(o.host, OLLAMA_HOST);
        let o = Ollama::new("http://127.0.0.1:11434/", "llama3", canned(200, r#"{"models":[{"name":"llama3:8b"}]}"#));
        assert_eq!(o.check(), None, "a bare name matches any tag");
        let o = Ollama::new("", "phi4", canned(200, r#"{"models":[]}"#));
        assert!(o.check().unwrap().contains("ollama pull phi4"));
    }

    #[test]
    fn ollama_holds_the_model_briefly_except_during_a_call_and_can_drop_it() {
        let sent = |o: &mut Ollama, net: &Canned| -> Value {
            o.chat(&Request { instructions: "i".into(), prompt: "p".into(), max_tokens: 10, lists: vec![], greedy: true }).unwrap();
            serde_json::from_slice(net.seen.lock().unwrap().last().unwrap().body.as_ref().unwrap()).unwrap()
        };
        let net = canned(200, r#"{"message":{"content":"ok"}}"#);
        let mut after = Ollama::new("", "qwen2.5:7b", net.clone());
        assert_eq!(sent(&mut after, &net)["keep_alive"], KEEP_ALIVE, "a summary or a question holds it two minutes");
        let mut live = Ollama::new("", "qwen2.5:7b", net.clone()).live();
        assert_eq!(sent(&mut live, &net)["keep_alive"], KEEP_ALIVE_LIVE, "a call holds it through quiet stretches");

        let net = canned(200, "{}");
        Ollama::new("", "qwen2.5:7b", net.clone()).unload().unwrap();
        let r = net.seen.lock().unwrap()[0].clone();
        assert_eq!((r.method, r.url.as_str()), ("POST", "http://127.0.0.1:11434/api/generate"));
        let body: Value = serde_json::from_slice(r.body.as_ref().unwrap()).unwrap();
        assert_eq!(body, json!({"model": "qwen2.5:7b", "keep_alive": 0}), "no prompt, so nothing runs and nothing loads");
        assert!(Ollama::new("", "qwen2.5:7b", canned(404, "model not found")).unload().unwrap_err().contains("404"));
    }

    #[test]
    fn a_question_carries_the_conversation() {
        let earlier = vec![QuestionTurn { question: "Who calls?".into(), answer: "Ted.".into(), by: None, asked_at: crate::notes::now() }];
        let p = questions::prompt("Permit call", "", "", "", "  bring forms ", &earlier, "When?");
        assert_eq!(p, "Meeting: Permit call\n\nTranscript so far:\n(nothing yet)\n\nJohn's notes:\nbring forms\n\nEarlier in this conversation:\nJohn: Who calls?\nYou: Ted.\n\nJohn asks: When?");
    }

    fn call() -> Vec<crate::notes::TranscriptSegment> {
        use crate::notes::TranscriptSegment as S;
        vec![
            S::new(105.0, 110.0, "Others", "Okay, the garden permit is due Friday and the forms are at the office."),
            S::new(115.0, 120.0, "Others", "Pat said the shed plans still need a second review."),
            S::new(125.0, 128.0, "You", "I can pick up the forms tomorrow."),
        ]
    }

    #[test]
    fn a_cited_line_the_transcript_does_not_have_is_left_out() {
        let answer = "Sure, let's continue listing:\n\n[1:45] Others: The garden permit is due Friday and the forms are at the office.\n[1:55] Others: The customer reported the touchpad cursor jumping after the update.\n[3:10] Others: We logged it as a known issue.";
        let out = questions::ground(answer, "ok keep listing", &call());
        assert!(out.contains("garden permit is due Friday"), "a real line stays: {out}");
        assert!(!out.contains("touchpad") && !out.contains("known issue"), "invented lines go: {out}");
        assert!(out.ends_with("(Left out 2 lines that the transcript does not have.)"), "{out}");
    }

    #[test]
    fn an_answer_that_is_all_invention_says_it_cannot_find_it() {
        let answer = "Sure, let's continue listing:\n\n[1:45] Others: Moving on, the tablet touchpad keeps jumping around.\n[9:05] Others: We logged it.";
        assert_eq!(questions::ground(answer, "keep listing", &call()), "I can't find that in the transcript so far.");
    }

    #[test]
    fn a_made_up_quote_goes_and_a_real_one_stays() {
        let answer = "Pat's point: \"the shed plans still need a second review\".\nSomeone said \"we should cancel the whole garden project this week\".";
        let out = questions::ground(answer, "what did they say?", &call());
        assert!(out.contains("second review") && !out.contains("cancel"), "{out}");
    }

    #[test]
    fn a_quote_across_three_lines_stays() {
        let answer = "They said \"the forms are at the office, Pat said the shed plans still need a second review, I can pick up the forms tomorrow\".";
        assert_eq!(questions::ground(answer, "what did they say?", &call()), answer);
    }

    #[test]
    fn a_paraphrase_without_citations_is_left_alone() {
        let answer = "They're on the garden permit: it's due Friday, and John offered to pick up the forms.";
        assert_eq!(questions::ground(answer, "what's going on?", &call()), answer);
    }

    #[test]
    fn coaching_is_cut_unless_he_asks_for_it() {
        let answer = "They're on the garden permit, due Friday.\n\nOne thing to do better: Ask Pat about the shed.\nIt would help.\n\nSuggestion: Clarify the forms.";
        assert_eq!(questions::ground(answer, "what are they talking about?", &call()), "They're on the garden permit, due Friday.");
        assert_eq!(questions::ground(answer, "How am I doing? Any feedback?", &call()), answer);
    }

    #[test]
    fn the_status_says_how_far_behind_the_transcript_is() {
        assert_eq!(questions::status_line("qwen2.5:7b", None), "Status: you are qwen2.5:7b, running locally on John's Mac, so nothing leaves the Mac.");
        assert_eq!(questions::status_line("qwen2.5:7b", Some((130.0, 125.0))), "Status: you are qwen2.5:7b, running locally on John's Mac, so nothing leaves the Mac. The call is live at 2:10; the newest transcript line is at 2:05, so the transcript is current: 5 seconds behind the call (seconds, not minutes).");
        assert!(questions::status_line("Claude Opus 5.6", None).contains("go to Anthropic"));
        assert!(questions::status_line("qwen2.5:7b", Some((190.0, 125.0))).ends_with("so the transcript is 65 seconds behind the call (seconds, not minutes)."));
    }

    #[test]
    fn the_chat_is_told_the_names_rule_and_never_to_coach_unasked() {
        assert!(questions::SYSTEM.contains("Never say that a person has not spoken"));
        assert!(questions::SYSTEM.contains("Never invent a line"));
        assert!(questions::SYSTEM.contains("unless he asks for advice"));
        assert!(questions::SYSTEM.contains("two or three short sentences"));
        assert!(crate::meeting::summary::MEETING_INSTRUCTIONS.contains("never by an email address"));
    }

    #[test]
    fn a_question_about_lin_flow_is_flagged_as_one() {
        assert!(questions::about_lin_flow("so what chat doe sthis talk to?") || questions::about_lin_flow("so what chat does this talk to?"));
        assert!(questions::about_lin_flow("Which model are you?"));
        assert!(!questions::about_lin_flow("what is Pat talking about?"));
        let p = questions::prompt("Call", "", "", "", "", &[], "what model is this?");
        assert!(p.contains("This question is about you and Lin Flow"));
        assert!(!questions::prompt("Call", "", "", "", "", &[], "what did Pat say?").contains("about you and Lin Flow"));
    }

    #[test]
    fn a_question_about_someone_the_transcript_cannot_place_is_said_so() {
        let invited = vec!["Pat Lee".to_string(), "Sam Roe".to_string(), "J Roe".to_string()];
        assert_eq!(questions::person_asked("what is pat talking about?", &invited), Some("Pat Lee"));
        assert_eq!(questions::person_asked("what is going on?", &invited), None);
        assert_eq!(questions::person_asked("j/k what now", &invited), None, "a one-letter name is never matched");
        let segs = call();
        assert!(questions::named_lately("Pat Lee", &segs, 0.0), "Pat is named at 1:55");
        assert!(!questions::named_lately("Pat Lee", &segs, 121.0), "but not since 2:01");
        let named = vec![crate::notes::TranscriptSegment::new(130.0, 133.0, "Pat Lee", "Sounds good.")];
        assert!(questions::named_lately("Pat Lee", &named, 121.0), "a line the call window named counts");
        assert!(questions::cannot_tell("Pat Lee").starts_with("I can't tell which voice is Pat's"));
        assert!(questions::about_answer("qwen2.5:7b", Some((130.0, 125.0))).contains("reaches 2:05 of 2:10"));
    }

    #[test]
    fn an_echo_of_the_prompt_is_left_out() {
        let answer = "[1:45] Others: Okay, the garden permit is due Friday and the forms are at the office.\n\nJohn asks: ok keep listing\n\n[3:30] You: The next item is the budget for the new shed roof.";
        let out = questions::ground(answer, "ok keep listing", &call());
        assert!(!out.contains("John asks") && !out.contains("budget"), "{out}");
    }
}
