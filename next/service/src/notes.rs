//! Everything done to a meeting note outside the recording itself: which model writes notes,
//! the pass over the recording, summaries, the recap, asking about a meeting, renaming, relabeling the
//! speakers, deleting.

use crate::context::Context;
use crate::engine::{self, SlotRecognizer};
use crate::events::{Event, NoteEvent, Toast, ToastAction};
use linflow_core::llm::{self, Ollama};
use linflow_core::meeting::detect::Recap;
use linflow_core::meeting::summary::{self, Kind, NoteModel};
use linflow_core::meeting::tracker::Tracker;
use linflow_core::audio_export::{self, Format};
use linflow_core::notes::{follow_title, transcript_text, AudioExportRecord, MeetingNote, QuestionTurn, TranscriptSegment};
use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// The local model every meeting uses, through Ollama. Nothing from a meeting leaves the
/// computer (John, 2026-10-30): his work calls must never reach Claude, and he wants no split
/// between work and personal calls, so Claude is out for meetings altogether, saved key or not.
/// The default model is the bigger one; a computer that only has the small one uses it.
pub fn local_model(ctx: &Context) -> Result<Ollama, String> {
    pick_local(&ctx.settings(), ctx.net.clone())
}

/// The small model was the default until 2026-10-30, and every settings save wrote it down, so
/// a saved "qwen2.5:3b" is the old default rather than a choice: it moves up to the bigger
/// model once that is pulled.
fn pick_local(s: &linflow_core::settings::Settings, net: Arc<dyn linflow_core::net::Transport>) -> Result<Ollama, String> {
    let saved = s.ollama_model.trim();
    let default = saved.is_empty() || saved == llm::OLLAMA_MODEL || saved == llm::OLLAMA_SMALL_MODEL;
    let first = if default { llm::OLLAMA_MODEL } else { saved };
    let chosen = Ollama::new(&s.ollama_host, first, net.clone());
    let Some(why) = chosen.check() else { return Ok(chosen) };
    if default {
        let small = Ollama::new(&s.ollama_host, llm::OLLAMA_SMALL_MODEL, net);
        if small.check().is_none() {
            return Ok(small);
        }
    }
    Err(why)
}

/// The model for running notes and the call tracker, held loaded for the whole call.
pub fn running_notes_model(ctx: &Context) -> Result<Box<dyn NoteModel + Send>, String> {
    local_model(ctx).map(|m| Box::new(m.live()) as Box<dyn NoteModel + Send>)
}

/// Gives the local model's memory back once a call's last pass is done. The pass over the
/// recording takes minutes, and the summary after it loads the model again in a few seconds.
pub fn free_local_model(ctx: &Context) {
    match local_model(ctx).and_then(|m| m.unload().map(|()| m.model)) {
        Ok(model) => log::info!("meeting: {model} unloaded until the summary"),
        Err(why) => log::info!("meeting: could not unload the local model: {why}"),
    }
}

/// The model for summaries, recaps and questions.
/// How the call chat names Claude when it answers.
pub const CLAUDE_LABEL: &str = "Claude Opus 5.5";
/// How much of the newest transcript Claude is sent with a question: about the last 10 minutes
/// of talk. What came before reaches it as the running notes.
pub const CLAUDE_TRANSCRIPT_CHARACTERS: usize = 16_000;

pub fn summary_model(ctx: &Context) -> Result<Box<dyn NoteModel + Send>, String> {
    local_model(ctx).map(|m| Box::new(m) as Box<dyn NoteModel + Send>).map_err(|why| format!("No model to write notes with: {}", lower_first(&why)))
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Work on notes that runs off the window's thread: one pass over a recording at a time, the
/// rest queued, and one summary per note at a time.
pub struct NoteWork {
    ctx: Arc<Context>,
    transcribing: Mutex<Option<String>>,
    queue: Mutex<VecDeque<(String, bool)>>,
    summarizing: Mutex<HashSet<String>>,
    asking: Mutex<HashSet<String>>,
    saving_audio: Mutex<HashSet<String>>,
}

impl NoteWork {
    pub fn new(ctx: Arc<Context>) -> Arc<NoteWork> {
        Arc::new(NoteWork { ctx, transcribing: Mutex::new(None), queue: Mutex::new(VecDeque::new()), summarizing: Mutex::new(HashSet::new()), asking: Mutex::new(HashSet::new()), saving_audio: Mutex::new(HashSet::new()) })
    }

    fn status(&self, id: &str, text: Option<String>) {
        self.ctx.emit(Event::Note { event: NoteEvent::Status { id: id.into(), text } });
    }

    fn error(&self, text: impl Into<String>) {
        self.ctx.emit(Event::Note { event: NoteEvent::Error { text: text.into() } });
    }

    pub fn busy(&self, id: &str) -> Option<&'static str> {
        if self.transcribing.lock().unwrap().as_deref() == Some(id) {
            return Some("transcribing");
        }
        if self.summarizing.lock().unwrap().contains(id) {
            return Some("summarizing");
        }
        if self.saving_audio.lock().unwrap().contains(id) {
            return Some("saving audio");
        }
        None
    }

    /// Rebuilds a note's transcript from its saved audio, then, when `then_summarize`, writes the
    /// summary and shows the recap. Runs after every meeting; the window offers it again for any
    /// note with audio, which is how a better model later improves an old meeting.
    pub fn transcribe_from_audio(self: &Arc<Self>, id: &str, then_summarize: bool) {
        if !self.ctx.notes.has_audio(id) {
            self.error("This meeting has no saved audio to transcribe.");
            return;
        }
        {
            let mut cur = self.transcribing.lock().unwrap();
            if cur.is_some() {
                let mut q = self.queue.lock().unwrap();
                if cur.as_deref() != Some(id) && !q.iter().any(|(q, _)| q == id) {
                    q.push_back((id.to_string(), then_summarize));
                }
                return;
            }
            *cur = Some(id.to_string());
        }
        let me = self.clone();
        let id = id.to_string();
        std::thread::Builder::new()
            .name("linflow.transcribe".into())
            .spawn(move || {
                me.run_transcribe(&id, then_summarize);
                *me.transcribing.lock().unwrap() = None;
                let next = me.queue.lock().unwrap().pop_front();
                if let Some((next, s)) = next {
                    me.transcribe_from_audio(&next, s);
                }
            })
            .ok();
    }

    fn run_transcribe(self: &Arc<Self>, id: &str, then_summarize: bool) {
        // The model loads for a few seconds after launch; a recovered note waits for it.
        let mut waits = 0;
        while !self.ctx.engine.is_loaded() {
            self.status(id, Some("Waiting for the speech model…".into()));
            waits += 1;
            if waits > 90 {
                self.status(id, None);
                self.error("The speech model did not load, so the transcript was not rebuilt from the audio.");
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        self.status(id, Some("Reading the recording…".into()));
        let settings = self.ctx.settings();
        let mut rec = SlotRecognizer { slot: self.ctx.engine.clone(), options: engine::options(&settings, &self.ctx.dictionary.terms()) };
        let cleaner = self.ctx.dictionary.cleaner(&settings, false);
        let started = std::time::Instant::now();
        let me = self.clone();
        let note_id = id.to_string();
        let mut progress = move |p: &str| me.status(&note_id, Some(format!("From the recording: {p}")));
        // With voice ID on, a line two people share is cut where the voice changes, when the
        // speaker model is at hand: the transcript never waits for it to download.
        let voice_model = if settings.voice_id { crate::voices::speaker_model_if_ready() } else { None };
        if settings.voice_id && voice_model.is_none() {
            log::warn!("voices: the speaker model is not ready; lines are not cut where the voice changes");
        }
        let differ = voice_model.as_deref().map(linflow_core::meeting::voices::differ);
        let differ = differ.as_ref().map(|d| d as linflow_core::meeting::regions::Differ);
        match linflow_core::meeting::regions::transcribe_note(&self.ctx.notes, id, &mut rec, &cleaner, differ, &mut progress) {
            // Resumed while the pass ran: the live lines since are newer than this, and the pass
            // after the next stop covers all of it.
            Ok(_) if self.ctx.notes.load(id).is_some_and(|n| n.ended_at.is_none()) => {
                log::info!("notes: {id} was resumed during the pass over its audio; that pass is set aside");
                self.status(id, None);
                return;
            }
            Ok(segments) => {
                let model = self.ctx.engine.describe().map(|(m, _)| m).unwrap_or_default();
                if let Err(e) = self.ctx.notes.replace_transcript(id, &segments, &model) {
                    self.error(format!("Could not save the transcript: {e}"));
                } else {
                    log::info!("notes: {id} transcribed from audio: {} segments in {:.1} s", segments.len(), started.elapsed().as_secs_f64());
                    self.ctx.emit(Event::Note { event: NoteEvent::Transcript { id: id.into() } });
                    if self.ctx.settings().voice_id {
                        let pass = |ctx: &Context, id: &str| {
                            if let Err(why) = crate::voices::run(ctx, id, true, crate::voices::FINAL_BUDGET, &mut crate::voices::Cache::new(), &|| true) {
                                log::warn!("voices: {why}; the lines keep the names the call window gave");
                            }
                            ctx.emit(Event::Note { event: NoteEvent::Transcript { id: id.into() } });
                        };
                        if crate::voices::speaker_model_if_ready().is_some() {
                            self.status(id, Some("Telling the voices apart…".into()));
                            pass(&self.ctx, id);
                        } else {
                            // The model is still to fetch: the summary goes ahead with the names
                            // the call window gave, and the voices are placed when it arrives.
                            log::info!("voices: the speaker model is not ready; placing the voices after it is fetched");
                            let (ctx, id) = (self.ctx.clone(), id.to_string());
                            let _ = std::thread::Builder::new().name("linflow.voices.final".into()).spawn(move || pass(&ctx, &id));
                        }
                    }
                }
            }
            Err(e) => {
                log::error!("notes: transcribing {id} from audio: {e}");
                self.error(e);
            }
        }
        self.status(id, None);
        if then_summarize {
            self.summarize(id, true);
        }
    }

    /// The write-up: summary, decisions, action items, open questions. `recap_after` shows the
    /// end-of-call recap once it is written, the proof that both sides were heard.
    pub fn summarize(self: &Arc<Self>, id: &str, recap_after: bool) {
        let segments = self.ctx.notes.transcript_named(id);
        if segments.is_empty() {
            if recap_after {
                self.show_recap(id);
            } else {
                self.error("Nothing to summarize yet.");
            }
            return;
        }
        if !self.summarizing.lock().unwrap().insert(id.to_string()) {
            return;
        }
        let me = self.clone();
        let id = id.to_string();
        std::thread::Builder::new()
            .name("linflow.summary".into())
            .spawn(move || {
                match summary_model(&me.ctx) {
                    Ok(mut model) => {
                        let note = me.ctx.notes.load(&id);
                        let title = note.as_ref().map(|n| n.heading()).unwrap_or_else(|| "Meeting".into());
                        me.status(&id, Some("Summarizing…".into()));
                        let me2 = me.clone();
                        let id2 = id.clone();
                        let mut progress = move |p: &str| me2.status(&id2, Some(p.to_string()));
                        match summary::summarize(model.as_mut(), &transcript_text(&segments, true), &title, Kind::Meeting, &mut progress) {
                            Ok(text) => {
                                let _ = me.ctx.notes.save_summary(&id, &text);
                                if let Some(mut n) = me.ctx.notes.load(&id) {
                                    n.summary_model = Some(model.name());
                                    let _ = me.ctx.notes.save(&n);
                                }
                                me.ctx.emit(Event::Note { event: NoteEvent::Summary { id: id.clone(), text } });
                            }
                            Err(e) => me.error(e.to_string()),
                        }
                    }
                    Err(why) => {
                        if !recap_after {
                            me.error(why);
                        }
                    }
                }
                me.status(&id, None);
                me.summarizing.lock().unwrap().remove(&id);
                if recap_after {
                    me.show_recap(&id);
                }
            })
            .ok();
    }

    /// "What did I miss": a few bullets on the last `minutes`, put above the summary.
    pub fn recap(self: &Arc<Self>, id: &str, minutes: f64) {
        let segments = self.ctx.notes.transcript_named(id);
        let latest = segments.last().map(|s| s.end).unwrap_or(0.0);
        let recent: Vec<TranscriptSegment> = segments.into_iter().filter(|s| s.end >= latest - minutes * 60.0).collect();
        if recent.is_empty() {
            self.error("Nothing to summarize yet.");
            return;
        }
        if !self.summarizing.lock().unwrap().insert(id.to_string()) {
            return;
        }
        let me = self.clone();
        let id = id.to_string();
        std::thread::spawn(move || {
            match summary_model(&me.ctx) {
                Ok(mut model) => {
                    let title = me.ctx.notes.load(&id).map(|n| n.heading()).unwrap_or_else(|| "Meeting".into());
                    me.status(&id, Some("Catching up…".into()));
                    match summary::summarize(model.as_mut(), &transcript_text(&recent, true), &title, Kind::Recap, &mut |_| {}) {
                        Ok(text) => {
                            let previous = me.ctx.notes.summary(&id).unwrap_or_default();
                            let previous = if previous.starts_with("**Recap") { String::new() } else { previous };
                            let combined = format!("**Recap of the last {} minutes**\n\n{text}{}", minutes as u32, if previous.is_empty() { String::new() } else { format!("\n\n---\n\n{previous}") });
                            me.ctx.emit(Event::Note { event: NoteEvent::Summary { id: id.clone(), text: combined } });
                        }
                        Err(e) => me.error(e.to_string()),
                    }
                }
                Err(why) => me.error(why),
            }
            me.status(&id, None);
            me.summarizing.lock().unwrap().remove(&id);
        });
    }

    /// The end-of-call line: how long, how much each side spoke, what the summary found.
    pub fn show_recap(&self, id: &str) {
        let Some(note) = self.ctx.notes.load(id) else { return };
        let segments = self.ctx.notes.transcript(id);
        let summary = self.ctx.notes.summary(id);
        let other = note.calendar.as_ref().and_then(|c| c.one_on_one());
        let sentence = Recap::of(note.duration_seconds, &segments, summary.as_deref()).with_other(other).sentence();
        log::info!("recap: {} {sentence}", note.title);
        self.ctx.emit(Event::Note { event: NoteEvent::Recap { id: id.into(), sentence: sentence.clone() } });
        let mut toast = Toast::new(format!("{} saved", note.title), sentence).seconds(12.0).on_click(ToastAction::OpenNote { id: id.into() });
        if segments.iter().all(|s| s.speaker != linflow_core::meeting::OTHERS) && note.used_system_audio {
            toast = toast.warning();
        }
        self.ctx.toast(toast);
    }

    /// One question about a note, saved with it. Claude answers through John's Claude Code when
    /// the setting is on and `claude` is installed, streaming into the chat as it writes; the local
    /// model answers when it is not, or when Claude Code fails or is slow, and the answer says
    /// which one wrote it. Running notes, the tracker and the summary never leave the Mac.
    pub fn ask(self: &Arc<Self>, id: &str, question: &str) {
        let q = question.trim().to_string();
        if q.is_empty() || !self.asking.lock().unwrap().insert(id.to_string()) {
            return;
        }
        let me = self.clone();
        let id = id.to_string();
        std::thread::spawn(move || {
            me.answer(&id, &q);
            me.asking.lock().unwrap().remove(&id);
        });
    }

    fn answer(&self, id: &str, q: &str) {
        let note = self.ctx.notes.load(id);
        let title = note.as_ref().map(|n| n.heading()).unwrap_or_else(|| "Meeting".into());
        let notes = self.ctx.notes.notes_text(id);
        let running = self.ctx.notes.running_notes(id);
        let mut turns = self.ctx.notes.questions(id);
        let segments = self.ctx.notes.transcript_named(id);
        // During a call: how far into it John is, and where the transcript has got to.
        let live = note.as_ref().filter(|n| n.ended_at.is_none()).map(|n| {
            let recording = (linflow_core::notes::now() - n.created_at).num_milliseconds() as f64 / 1000.0;
            (recording, segments.last().map(|s| s.end).unwrap_or(0.0))
        });
        let claude = if self.ctx.settings().chat_with_claude { crate::claude_code::find() } else { None };
        let finish = |answer: String, by: String, turns: &mut Vec<QuestionTurn>| {
            turns.push(QuestionTurn { question: q.to_string(), answer, by: Some(by), asked_at: linflow_core::notes::now() });
            let _ = self.ctx.notes.save_questions(id, turns);
            self.ctx.emit(Event::Note { event: NoteEvent::Answer { id: id.to_string() } });
        };
        if llm::questions::about_lin_flow(q) {
            let by = if claude.is_some() { CLAUDE_LABEL.to_string() } else { "Lin Flow".to_string() };
            finish(llm::questions::about_answer(&by, live), "Lin Flow".into(), &mut turns);
            return;
        }
        let invited: Vec<String> = note.as_ref().and_then(|n| n.calendar.as_ref()).map(|c| c.attendees.iter().map(|a| a.label()).collect()).unwrap_or_default();
        let newest = segments.last().map(|s| s.end).unwrap_or(0.0);
        // What the model is asked, and what goes before its answer.
        let (asked, lead) = match llm::questions::person_asked(q, &invited) {
            // In a one-on-one every remote voice is theirs.
            Some(name) if invited.len() > 1 && !llm::questions::named_lately(name, &segments, newest - 120.0) => (llm::questions::LAST_LINES.to_string(), Some(llm::questions::cannot_tell(name))),
            _ => (q.to_string(), None),
        };
        let lead_in = |answer: &str| match &lead {
            Some(lead) => format!("{lead} {answer}"),
            None => answer.to_string(),
        };
        let mut fell_back = None;
        if let Some(bin) = claude {
            // The newest stretch of the call and the running notes before it: enough for Opus,
            // small enough to answer quickly.
            let status = llm::questions::status_line(CLAUDE_LABEL, live);
            let earlier = &turns[turns.len().saturating_sub(4)..];
            let transcript = summary::tail(&transcript_text(&segments, true), CLAUDE_TRANSCRIPT_CHARACTERS);
            let prompt = llm::questions::prompt(&title, &status, &running, &transcript, &notes, earlier, &asked);
            let started = std::time::Instant::now();
            let mut shown = std::time::Instant::now() - std::time::Duration::from_secs(1);
            let mut partial = |text: &str| {
                if shown.elapsed().as_millis() >= 200 {
                    shown = std::time::Instant::now();
                    self.ctx.emit(Event::Note { event: NoteEvent::Answering { id: id.to_string(), text: lead_in(text) } });
                }
            };
            // John's notes folder, when he set one: Claude runs there and may read it.
            let notes_folder = notes_folder(&self.ctx.settings().chat_folder);
            let (folder, system, whole) = match &notes_folder {
                Some(dir) => (dir.clone(), format!("{}{}", llm::questions::SYSTEM, llm::questions::FOLDER_RULE), crate::claude_code::WHOLE_ANSWER_READING),
                None => (std::env::temp_dir().join("linflow-call-chat"), llm::questions::SYSTEM.to_string(), crate::claude_code::WHOLE_ANSWER),
            };
            match crate::claude_code::ask(&bin, &folder, notes_folder.is_some(), &system, &prompt, crate::claude_code::FIRST_WORDS, whole, &mut partial) {
                Ok(answer) => {
                    log::info!("ask: answered by Claude Code in {:.1} s", started.elapsed().as_secs_f64());
                    finish(lead_in(&llm::questions::ground(&answer, q, &segments)), CLAUDE_LABEL.into(), &mut turns);
                    return;
                }
                Err(why) => {
                    log::error!("ask: Claude Code: {why}; the local model answers");
                    fell_back = Some(why);
                }
            }
        }
        let mut model = match summary_model(&self.ctx) {
            Ok(m) => m,
            Err(why) => return self.error(why),
        };
        let status = llm::questions::status_line(&model.name(), live);
        // The local model's window holds the newest transcript and the latest questions; older
        // questions drop out before the transcript gets short.
        let mut earlier = &turns[turns.len().saturating_sub(3)..];
        let room = |earlier: &[QuestionTurn]| model.window_characters().saturating_sub(llm::questions::prompt(&title, &status, "", "", &notes, earlier, &asked).len());
        while !earlier.is_empty() && room(earlier) < 2_000 {
            earlier = &earlier[1..];
        }
        let transcript = summary::tail(&transcript_text(&segments, true), room(earlier).max(1_000));
        let prompt = llm::questions::prompt(&title, &status, "", &transcript, &notes, earlier, &asked);
        let request = summary::Request { instructions: llm::questions::SYSTEM.into(), prompt, max_tokens: 800, lists: vec![], greedy: false };
        match model.complete(&request) {
            Ok(answer) => {
                let by = match fell_back {
                    Some(why) => format!("{} (Claude Code: {})", model.name(), why.trim_end_matches('.')),
                    None => model.name(),
                };
                let mut turns = turns;
                finish(lead_in(&llm::questions::ground(&answer, q, &segments)), by, &mut turns);
            }
            Err(e) => {
                log::error!("ask: {e}");
                self.error(e.to_string());
            }
        }
    }

    /// Both sides of a meeting as one file at `to`, leveled and mixed (`audio_export`), with its
    /// progress as the note's status. The file is remembered on the note, so it takes the note's
    /// new title when the note is renamed.
    pub fn save_audio(&self, id: &str, to: &Path, format: Format) -> Result<(), String> {
        let note = self.ctx.notes.load(id).ok_or("That meeting is gone.")?;
        if !self.saving_audio.lock().unwrap().insert(id.to_string()) {
            return Err("This meeting's audio is already being saved.".into());
        }
        let started = std::time::Instant::now();
        let mut shown = -1;
        let result = audio_export::export_note(&self.ctx.notes.folder(id), &note.title, to, format, &mut |p| {
            let percent = (p * 100.0) as i32;
            if percent != shown {
                shown = percent;
                self.status(id, Some(format!("Saving audio… {percent}%")));
            }
        });
        self.saving_audio.lock().unwrap().remove(id);
        self.status(id, None);
        let r = result.map_err(|e| {
            log::error!("notes: saving the audio of {id}: {e}");
            format!("The audio was not saved: {e}")
        })?;
        let size = std::fs::metadata(to).map(|m| m.len()).unwrap_or(0);
        let gains: Vec<String> = r.gains.iter().map(|(k, g)| format!("{k} {g:+.1} dB")).collect();
        log::info!(
            "notes: {id} audio saved as {}, {:.0} s, {:.1} MB, {}, {} (call {:+.2} s from the mic), in {:.1} s",
            format.ext(),
            r.seconds,
            size as f64 / 1e6,
            gains.join(", "),
            r.coupling.name(),
            r.delay,
            started.elapsed().as_secs_f64()
        );
        if let Some(mut n) = self.ctx.notes.load(id) {
            let path = to.to_string_lossy().into_owned();
            let mut exports: Vec<AudioExportRecord> = n.audio_exports.take().unwrap_or_default().into_iter().filter(|e| e.path != path).collect();
            exports.push(AudioExportRecord { path, title: note.title.clone() });
            n.audio_exports = Some(exports);
            if n.title != note.title {
                follow(&mut n); // renamed while it saved
            }
            self.ctx.notes.save(&n).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn is_saving_audio(&self, id: &str) -> bool {
        self.saving_audio.lock().unwrap().contains(id)
    }

    pub fn is_asking(&self, id: &str) -> bool {
        self.asking.lock().unwrap().contains(id)
    }
}

/// One writer at a time for `tracker.json`: the tracker's pass and John's ticks both write it,
/// and a pass takes seconds, so each reads the file again under this lock before it writes.
static TRACKER: Mutex<()> = Mutex::new(());

/// Changes a note's tracker, saves it and tells the window.
pub fn update_tracker(ctx: &Context, id: &str, change: impl FnOnce(&mut Tracker) -> bool) -> Result<Tracker, String> {
    let _one = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
    let mut t = ctx.notes.tracker(id);
    if change(&mut t) {
        ctx.notes.save_tracker(id, &t).map_err(|e| e.to_string())?;
        ctx.emit(Event::Note { event: NoteEvent::Tracker { id: id.into(), tracker: t.clone() } });
    }
    Ok(t)
}

/// Ticks a tracker item off, or back on.
pub fn toggle_tracker(ctx: &Context, id: &str, item: &str) -> Result<Tracker, String> {
    update_tracker(ctx, id, |t| t.toggle(item))
}

/// Renames a note. An empty title keeps the old one.
pub fn rename(ctx: &Context, id: &str, title: &str) -> Result<MeetingNote, String> {
    let mut note = ctx.notes.load(id).ok_or("That meeting is gone.")?;
    let title = title.trim();
    if title.is_empty() || title == note.title {
        return Ok(note);
    }
    note.title = title.to_string();
    follow(&mut note);
    ctx.notes.save(&note).map_err(|e| e.to_string())?;
    ctx.emit(Event::Note { event: NoteEvent::Listed });
    Ok(note)
}

/// Ties a note to the calendar meeting it records: the meeting's time and invitees go in
/// `calendar`, and a note still on the date title Lin Flow made up takes the meeting's name. A
/// title John typed stays. Returns the note, or None when it is gone or was tied already.
pub fn attach_calendar(ctx: &Context, id: &str, meeting: &linflow_core::meeting::calendar::CalendarEvent) -> Result<Option<MeetingNote>, String> {
    let Some(mut note) = ctx.notes.load(id) else { return Ok(None) };
    if note.calendar.is_some() {
        return Ok(None);
    }
    note.calendar = Some(meeting.into());
    if linflow_core::meeting::title::is_automatic(&note.title) {
        note.title = meeting.title.clone();
        follow(&mut note);
    }
    ctx.notes.save(&note).map_err(|e| e.to_string())?;
    ctx.emit(Event::Note { event: NoteEvent::Listed });
    Ok(Some(note))
}

/// A new note for calendar meeting `meeting`, named after it with its time and invitees: the
/// Calendar section's Start note, for a meeting John wants on record before any offer shows.
pub fn create_for_meeting(ctx: &Context, meeting: &linflow_core::meeting::calendar::CalendarEvent) -> Result<MeetingNote, String> {
    let note = ctx.notes.create(&MeetingNote::default_title(chrono::Local::now())).map_err(|e| e.to_string())?;
    attach_calendar(ctx, &note.id, meeting)?.ok_or_else(|| "The new note went missing.".to_string())
}

/// Renames the audio files saved from a note to its title (`follow_title`).
fn follow(note: &mut MeetingNote) {
    let Some(exports) = &note.audio_exports else { return };
    let moved = follow_title(exports, &note.title);
    if &moved != exports {
        let names: Vec<&str> = moved.iter().filter_map(|e| Path::new(&e.path).file_name()?.to_str()).collect();
        log::info!("notes: {} saved audio renamed to follow the title: {names:?}", note.id);
        note.audio_exports = Some(moved);
    }
}

/// Renames a speaker throughout a note's transcript: "Others" becomes "Dana" when only one
/// other person was on the call. The transcript file is rewritten whole; the audio is not
/// touched.
pub fn relabel(ctx: &Context, id: &str, from: &str, to: &str) -> Result<(), String> {
    let to = to.trim();
    if to.is_empty() || from == to {
        return Ok(());
    }
    // The names shown are what John renames. A line whose voice takes the name stays "Others" on
    // disk, so the voice passes after this still hear it and keep the name with the voice.
    let shown = ctx.notes.transcript_named(id);
    let voices = ctx.notes.voices(id);
    let which = voices.as_ref().map(|v| v.shown_as(from)).unwrap_or_default();
    let covered = |s: f64, e: f64| voices.as_ref().and_then(|v| v.voice_at(s, e)).is_some_and(|v| which.contains(&v));
    let (segments, changed) = linflow_core::meeting::voices::renamed_lines(&ctx.notes.transcript(id), &shown, from, to, covered);
    if changed == 0 {
        return Ok(());
    }
    let mut out = String::new();
    for s in &segments {
        out.push_str(&linflow_core::json::compact(s).map_err(|e| e.to_string())?);
        out.push('\n');
    }
    linflow_core::fsutil::write_atomic(&ctx.notes.transcript_path(id), out.as_bytes()).map_err(|e| e.to_string())?;
    crate::voices::renamed(ctx, id, from, to);
    let _ = ctx.notes.append_event(id, &format!("speaker {from:?} renamed to {to:?} on {changed} lines"));
    ctx.emit(Event::Note { event: NoteEvent::Transcript { id: id.into() } });
    Ok(())
}

/// The speakers a note's transcript names, "You" and "Others" first.
pub fn speakers(segments: &[TranscriptSegment]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in segments {
        if !out.contains(&s.speaker) {
            out.push(s.speaker.clone());
        }
    }
    out
}

/// The call chat's notes folder from the setting: `~` expanded, and only a folder that exists.
pub fn notes_folder(setting: &str) -> Option<std::path::PathBuf> {
    let setting = setting.trim();
    if setting.is_empty() {
        return None;
    }
    let path = match setting.strip_prefix("~/") {
        Some(rest) => home()?.join(rest),
        None if setting == "~" => home()?,
        None => std::path::PathBuf::from(setting),
    };
    (path.is_absolute() && path.is_dir()).then_some(path)
}

/// What `~` stands for: HOME, or on Windows the user profile, which is set for every app (HOME
/// there is only what a shell chose to set).
fn home() -> Option<std::path::PathBuf> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(name).map(std::path::PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::Sink;

    struct Tags(&'static str);
    impl linflow_core::net::Transport for Tags {
        fn send(&self, _: &linflow_core::net::HttpRequest) -> Result<linflow_core::net::HttpResponse, linflow_core::net::NetError> {
            Ok(linflow_core::net::HttpResponse { status: 200, body: format!(r#"{{"models":[{}]}}"#, self.0).into_bytes() })
        }
    }

    #[test]
    fn the_notes_folder_is_a_real_folder_or_nothing() {
        let home = home().unwrap();
        assert_eq!(notes_folder(""), None);
        assert_eq!(notes_folder("  "), None);
        assert_eq!(notes_folder("~"), Some(home.clone()));
        let dir = std::env::temp_dir().join(format!("linflow-notesfolder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(notes_folder(dir.to_str().unwrap()), Some(dir.clone()));
        assert_eq!(notes_folder(dir.join("missing").to_str().unwrap()), None);
        assert_eq!(notes_folder("relative/folder"), None);
        let file = dir.join("a.md");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(notes_folder(file.to_str().unwrap()), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_note_started_from_the_calendar_is_tied_to_its_meeting() {
        use linflow_core::meeting::calendar::{Attendee, CalendarEvent};
        let dir = std::env::temp_dir().join(format!("linflow-calnote-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sink: Sink = Arc::new(|_| {});
        let ctx = Context::new(dir.clone(), sink);
        let at = chrono::Utc::now();
        let meeting = CalendarEvent {
            id: "ev1".into(),
            title: "Design Review".into(),
            starts_at: at,
            ends_at: at + chrono::Duration::minutes(30),
            attendees: vec![Attendee { email: "pat@example.com".into(), name: None, organizer: false }],
            video: Some("Zoom".into()),
        };
        let note = create_for_meeting(&ctx, &meeting).unwrap();
        let saved = ctx.notes.load(&note.id).unwrap();
        assert_eq!(saved.title, "Design Review");
        assert_eq!(saved.calendar.map(|c| c.event_id), Some("ev1".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn meetings_use_the_bigger_local_model_then_the_small_one() {
        let s = linflow_core::settings::Settings::default();
        let both = pick_local(&s, Arc::new(Tags(r#"{"name":"qwen2.5:3b"},{"name":"qwen2.5:7b"}"#))).unwrap();
        assert_eq!(both.model, "qwen2.5:7b");
        let small = pick_local(&s, Arc::new(Tags(r#"{"name":"qwen2.5:3b"}"#))).unwrap();
        assert_eq!(small.model, "qwen2.5:3b", "a computer without the 7b keeps working");
        let why = pick_local(&s, Arc::new(Tags(""))).err().unwrap_or_default();
        assert!(why.contains("ollama pull qwen2.5:7b"), "{why}");
        let old_default = linflow_core::settings::Settings { ollama_model: "qwen2.5:3b".into(), ..s.clone() };
        assert_eq!(pick_local(&old_default, Arc::new(Tags(r#"{"name":"qwen2.5:3b"},{"name":"qwen2.5:7b"}"#))).unwrap().model, "qwen2.5:7b", "the old default moves up");
        let chosen = linflow_core::settings::Settings { ollama_model: "llama3.2:3b".into(), ..s };
        assert!(pick_local(&chosen, Arc::new(Tags(r#"{"name":"qwen2.5:3b"}"#))).is_err(), "a model John chose is not swapped for another");
    }

    #[test]
    fn tracker_ticks_and_passes_both_land() {
        use linflow_core::meeting::tracker::{Item, Kind};
        let dir = std::env::temp_dir().join(format!("linflow-tracker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let seen = Arc::new(Mutex::new(0));
        let s2 = seen.clone();
        let events: Sink = Arc::new(move |e| {
            if matches!(e, Event::Note { event: NoteEvent::Tracker { .. } }) {
                *s2.lock().unwrap() += 1;
            }
        });
        let ctx = Context::new(dir.clone(), events);
        let note = ctx.notes.create("Standup").unwrap();
        let item = |text: &str| Item { id: String::new(), kind: Kind::Question, at: 1.0, text: text.into(), detail: "Say when.".into(), done: false };
        update_tracker(&ctx, &note.id, |t| {
            t.add(vec![item("Can it land by Friday?")]);
            true
        })
        .unwrap();
        toggle_tracker(&ctx, &note.id, "q-1").unwrap();
        update_tracker(&ctx, &note.id, |t| {
            t.add(vec![item("Who owns the demo?")]);
            true
        })
        .unwrap();
        let t = ctx.notes.tracker(&note.id);
        assert_eq!(t.items.iter().map(|i| (i.id.as_str(), i.done)).collect::<Vec<_>>(), vec![("q-1", true), ("q-2", false)], "the tick survives the next pass");
        assert!(toggle_tracker(&ctx, &note.id, "q-9").is_ok(), "an unknown item changes nothing");
        assert_eq!(*seen.lock().unwrap(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_audio_is_remembered_and_follows_a_rename() {
        let dir = std::env::temp_dir().join(format!("linflow-saveaudio-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let events: Sink = Arc::new(|_| {});
        let ctx = Context::new(dir.clone(), events);
        let note = ctx.notes.create("Meeting Oct 26, 1:34 PM").unwrap();
        let tone: Vec<f32> = (0..32_000).map(|i| 0.05 * (i as f32 * 0.07).sin()).collect();
        linflow_core::wav::write(&ctx.notes.audio_path(&note.id, "mic"), &tone, 16_000).unwrap();
        let out = dir.join("Meeting Oct 26, 1.34 PM.wav");
        NoteWork::new(ctx.clone()).save_audio(&note.id, &out, Format::Wav).unwrap();
        assert!(out.exists());
        rename(&ctx, &note.id, "Budget: Q4").unwrap();
        let moved = dir.join("Budget. Q4.wav");
        assert!(moved.exists() && !out.exists(), "the file takes the note's new title");
        let saved = ctx.notes.load(&note.id).unwrap().audio_exports.unwrap();
        assert_eq!(saved, vec![AudioExportRecord { path: moved.to_string_lossy().into_owned(), title: "Budget: Q4".into() }]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
