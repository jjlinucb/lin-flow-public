//! Lin Flow running, minus its windows: dictation, the readback of hand edits, the meeting
//! recorder and meeting detection, wired to the platform layer. Whatever draws it (the
//! Tauri app, or a test) passes a `Sink` for events and calls the methods below; every method
//! returns quickly, and anything slow runs on a thread of its own.

pub mod calendar;
pub mod claude_code;
pub mod command;
pub mod context;
pub mod detect;
pub mod dictation;
pub mod dictionary;
pub mod engine;
pub mod events;
pub mod logging;
pub mod meeting;
pub mod notes;
pub mod readback;
pub mod update;
pub mod voices;

pub use context::Context;
pub use events::{DictationState, Event, NoteEvent, Sink, Toast, ToastAction};

use linflow_core::history::{self, HistoryEntry};
use linflow_core::hotkey::{Hotkey, HotkeyRecorder, Platform, Recorded, Signal};
use linflow_core::models;
use linflow_core::notes::{MeetingNote, QuestionTurn, TranscriptSegment};
use linflow_core::settings::Settings;
use linflow_core::text::glossary::Replacement;
use linflow_platform::HotkeyListener;
use serde::Serialize;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsView {
    pub count: usize,
    pub total_words: i64,
    pub words_per_minute: usize,
    pub streak_days: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DictionaryView {
    pub terms: Vec<String>,
    pub rules: Vec<Replacement>,
    pub pending: Vec<Replacement>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteDetail {
    pub note: MeetingNote,
    pub segments: Vec<TranscriptSegment>,
    pub my_notes: String,
    pub summary: String,
    pub running_notes: String,
    pub tracker: linflow_core::meeting::tracker::Tracker,
    pub questions: Vec<QuestionTurn>,
    /// The call chat's minute updates, oldest first.
    pub updates: Vec<linflow_core::meeting::now::Update>,
    pub has_audio: bool,
    pub recording: bool,
    pub elapsed: f64,
    pub busy: Option<String>,
    pub asking: bool,
    pub speakers: Vec<String>,
    /// What Save Audio writes on this computer: "mp3", or "wav" without LAME.
    pub audio_format: &'static str,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelView {
    pub id: String,
    pub label: String,
    pub installed: bool,
    pub size_mb: u32,
    pub note: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    pub settings: Settings,
    pub hotkey: String,
    pub hotkey_label: String,
    pub hotkey_presets: Vec<(String, String)>,
    /// The second talk key, empty for none, and its label.
    pub second_hotkey: String,
    pub second_hotkey_label: String,
    pub models: Vec<ModelView>,
    pub claude_ready: bool,
    pub data_dir: String,
    pub log_path: String,
    pub trusted: bool,
    pub platform: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusView {
    pub phase: String,
    pub label: String,
    pub hotkey_label: String,
    pub model: Option<String>,
    pub recording_note: Option<String>,
    pub elapsed: Option<f64>,
}

pub struct Service {
    pub ctx: Arc<Context>,
    pub dictation: Arc<dictation::Dictation>,
    pub readback: Arc<readback::Readback>,
    pub work: Arc<notes::NoteWork>,
    pub meetings: Arc<meeting::Meetings>,
    pub detection: Arc<detect::Detection>,
    hotkey: Arc<Mutex<Option<HotkeyListener>>>,
}

impl Service {
    /// Starts everything: the stores, the threads, the talk key, the model. `events` is called
    /// from many threads.
    pub fn start(events: Sink) -> Arc<Service> {
        let ctx = Context::new(linflow_core::paths::data_dir(), events);
        log::info!("{} starting; data in {}", linflow_core::paths::APP_FOLDER, ctx.data_dir.display());
        let settings = ctx.settings();
        let _ = ctx.history.prune_recordings(settings.audio_retention_days, chrono::Utc::now());
        let readback = readback::Readback::new(ctx.clone());
        let dictation = dictation::Dictation::new(ctx.clone(), readback.clone());
        let work = notes::NoteWork::new(ctx.clone());
        let meetings = meeting::Meetings::new(ctx.clone(), work.clone());
        let detection = detect::Detection::start(ctx.clone(), meetings.clone());
        let svc = Arc::new(Service { ctx: ctx.clone(), dictation: dictation.clone(), readback, work: work.clone(), meetings, detection, hotkey: Arc::new(Mutex::new(None)) });

        // Notes the app never stopped (a crash, a force quit) are closed, and their recording
        // gets the whole-file pass it missed.
        for note in ctx.notes.recover_unfinished() {
            log::info!("notes: recovered {} ({} s)", note.id, note.duration_seconds as u64);
            if settings.keep_meeting_audio && settings.transcribe_after_meeting && ctx.notes.has_audio(&note.id) {
                work.transcribe_from_audio(&note.id, false);
            }
        }
        svc.start_hotkey();
        dictation.load_model(&settings.model_id);
        svc
    }

    /// The talk key, retried every 3 s until the OS lets it watch the keyboard: on the Mac that
    /// waits for John's Accessibility and Input Monitoring grant.
    fn start_hotkey(self: &Arc<Self>) {
        // Headless checks drive press and release themselves and must not watch John's keyboard.
        if std::env::var_os("LINFLOW_NO_HOTKEY").is_some() {
            log::info!("LINFLOW_NO_HOTKEY set: no talk key");
            return;
        }
        let me = self.clone();
        std::thread::Builder::new()
            .name("linflow.hotkey-start".into())
            .spawn(move || {
                let mut logged = false;
                loop {
                    let d = me.dictation.clone();
                    let on_signal: linflow_platform::OnSignal = Arc::new(move |s| match s {
                        Signal::Press => d.press(),
                        Signal::Release => d.release(),
                        Signal::None => {}
                    });
                    match HotkeyListener::start(me.ctx.hotkeys(), on_signal) {
                        Ok(l) => {
                            *me.hotkey.lock().unwrap() = Some(l);
                            log::info!("talk keys: {}", me.ctx.hotkeys().iter().map(|h| h.label(Platform::current())).collect::<Vec<_>>().join(", "));
                            if me.dictation.hotkey_failed.swap(false, std::sync::atomic::Ordering::Relaxed) && me.ctx.engine.is_loaded() {
                                me.dictation.set_state(DictationState::Idle);
                            }
                            return;
                        }
                        Err(e) => {
                            if !logged {
                                log::error!("{e}");
                                logged = true;
                            }
                            me.dictation.hotkey_failed.store(true, std::sync::atomic::Ordering::Relaxed);
                            me.dictation.set_state(DictationState::Error("no keyboard access".into()));
                            std::thread::sleep(Duration::from_secs(3));
                        }
                    }
                }
            })
            .ok();
    }

    /// Closes an open meeting cleanly and frees the model. Called once, at quit.
    pub fn shutdown(&self) {
        self.meetings.stop(true);
        *self.hotkey.lock().unwrap() = None;
        self.ctx.engine.set(None);
        log::logger().flush();
    }

    pub fn status(&self) -> StatusView {
        let s = self.dictation.state();
        StatusView {
            phase: s.phase().into(),
            label: s.label(),
            hotkey_label: self.ctx.hotkey().label(Platform::current()),
            model: self.ctx.engine.describe().map(|(m, _)| m),
            recording_note: self.meetings.recording_id(),
            elapsed: self.meetings.elapsed(),
        }
    }

    // MARK: talk key

    pub fn set_hotkey(&self, raw: &str) -> Result<(), String> {
        let key = Hotkey::parse(raw, Platform::current()).ok_or("That is not a key Lin Flow can use.")?;
        self.ctx.update_settings(|s| s.hotkey = key.raw_value(Platform::current()));
        self.apply_hotkeys();
        log::info!("talk key set to {}", key.label(Platform::current()));
        Ok(())
    }

    /// The second talk key; an empty `raw` takes it away.
    pub fn set_second_hotkey(&self, raw: &str) -> Result<(), String> {
        let stored = if raw.trim().is_empty() {
            String::new()
        } else {
            Hotkey::parse(raw, Platform::current()).ok_or("That is not a key Lin Flow can use.")?.raw_value(Platform::current())
        };
        self.ctx.update_settings(|s| s.second_hotkey = stored.clone());
        self.apply_hotkeys();
        log::info!("second talk key set to {}", if stored.is_empty() { "none" } else { &stored });
        Ok(())
    }

    fn apply_hotkeys(&self) {
        if let Some(l) = self.hotkey.lock().unwrap().as_ref() {
            l.set_hotkeys(self.ctx.hotkeys());
        }
    }

    /// Settings' Record button: the next key, keys or mouse button pressed becomes the talk key,
    /// or the second one. Escape on its own cancels. The answer arrives as `Event::HotkeyRecorded`.
    pub fn record_hotkey(self: &Arc<Self>, second: bool) {
        let guard = self.hotkey.lock().unwrap();
        let Some(listener) = guard.as_ref() else {
            self.ctx.emit(Event::HotkeyRecorded { raw: None, label: None, second });
            return;
        };
        self.dictation.suspend(true);
        let escape = if Platform::current() == Platform::Mac { 53 } else { 0x1B };
        let mut recorder = HotkeyRecorder::default();
        let me = self.clone();
        listener.set_recorder(Some(Box::new(move |event| {
            match recorder.handle(event, escape) {
                Recorded::Pending => true,
                done => {
                    // Off the listener's thread: it holds the lock the recorder is cleared under.
                    let me = me.clone();
                    std::thread::spawn(move || me.finish_recording(done, second));
                    true
                }
            }
        })));
    }

    pub fn cancel_record_hotkey(self: &Arc<Self>) {
        self.finish_recording(Recorded::Cancelled, false);
    }

    fn finish_recording(self: &Arc<Self>, done: Recorded, second: bool) {
        if let Some(l) = self.hotkey.lock().unwrap().as_ref() {
            l.set_recorder(None);
        }
        self.dictation.suspend(false);
        match done {
            Recorded::Done(key) => {
                let raw = key.raw_value(Platform::current());
                let label = key.label(Platform::current());
                let _ = if second { self.set_second_hotkey(&raw) } else { self.set_hotkey(&raw) };
                self.ctx.emit(Event::HotkeyRecorded { raw: Some(raw), label: Some(label), second });
            }
            _ => self.ctx.emit(Event::HotkeyRecorded { raw: None, label: None, second }),
        }
    }

    // MARK: settings

    pub fn settings_view(&self) -> SettingsView {
        let p = Platform::current();
        let installed: Vec<String> = models::installed().iter().map(|p| models::id_from_path(p)).collect();
        let mut views: Vec<ModelView> = models::KNOWN
            .iter()
            .map(|m| ModelView {
                id: m.id.into(),
                label: format!("{} · {}", if m.engine == models::EngineKind::Parakeet { "Parakeet" } else { "Whisper" }, m.id),
                installed: installed.iter().any(|i| i == m.id),
                size_mb: m.size_mb,
                note: m.note.into(),
            })
            .collect();
        let extra: Vec<String> = installed.iter().filter(|i| !views.iter().any(|v| &v.id == *i)).cloned().collect();
        for id in extra {
            views.push(ModelView { label: id.clone(), id, installed: true, size_mb: 0, note: String::new() });
        }
        let key = self.ctx.hotkey();
        let mut presets: Vec<(String, String)> = Hotkey::presets(p).iter().map(|h| (h.raw_value(p), h.label(p))).collect();
        if !presets.iter().any(|(r, _)| *r == key.raw_value(p)) {
            presets.push((key.raw_value(p), key.label(p)));
        }
        SettingsView {
            settings: self.ctx.settings(),
            hotkey: key.raw_value(p),
            hotkey_label: key.label(p),
            hotkey_presets: presets,
            second_hotkey: self.ctx.second_hotkey().map(|h| h.raw_value(p)).unwrap_or_default(),
            second_hotkey_label: self.ctx.second_hotkey().map(|h| h.label(p)).unwrap_or_default(),
            models: views,
            claude_ready: linflow_core::llm::load_claude_key().is_some(),
            data_dir: self.ctx.data_dir.display().to_string(),
            log_path: logging::path().display().to_string(),
            trusted: linflow_platform::trusted(false),
            platform: if p == Platform::Mac { "mac".into() } else { "windows".into() },
        }
    }

    /// Saves new settings and applies what changed: the talk key, the model.
    pub fn set_settings(self: &Arc<Self>, new: Settings) {
        let old = self.ctx.settings();
        self.ctx.update_settings(|s| *s = new.clone());
        if new.hotkey != old.hotkey && !new.hotkey.is_empty() {
            let _ = self.set_hotkey(&new.hotkey);
        }
        if new.second_hotkey != old.second_hotkey {
            let _ = self.set_second_hotkey(&new.second_hotkey);
        }
        if new.model_id != old.model_id {
            self.dictation.load_model(&new.model_id);
        }
        if new.audio_retention_days != old.audio_retention_days {
            let _ = self.ctx.history.prune_recordings(new.audio_retention_days, chrono::Utc::now());
        }
    }

    /// Asks the OS for the grant the talk key needs, showing its dialog.
    pub fn request_access(&self) -> bool {
        linflow_platform::trusted(true)
    }

    // MARK: dictations

    /// Newest first.
    pub fn history(&self) -> Vec<HistoryEntry> {
        let mut all = self.ctx.history.all();
        all.reverse();
        all
    }

    pub fn stats(&self) -> StatsView {
        let entries = self.ctx.history.all();
        let local = history::stats_now(&entries);
        StatsView { count: local.count, total_words: local.total_words as i64, words_per_minute: local.words_per_minute, streak_days: local.streak_days as i64 }
    }

    pub fn delete_entry(&self, id: &str) -> Result<(), String> {
        self.ctx.history.delete(id).map_err(|e| e.to_string())?;
        self.ctx.emit(Event::HistoryChanged);
        Ok(())
    }

    pub fn edit_entry(&self, id: &str, text: &str) -> Result<(), String> {
        self.dictation.edit(id, text)
    }

    pub fn retry_entry(&self, id: &str) -> Result<HistoryEntry, String> {
        self.dictation.retry(id)
    }

    pub fn audio_path(&self, id: &str) -> Option<String> {
        let entry = self.ctx.history.all().into_iter().find(|e| e.id == id)?;
        self.ctx.history.audio_path(&entry).map(|p| p.display().to_string())
    }

    // MARK: dictionary

    pub fn dictionary(&self) -> DictionaryView {
        let d = &self.ctx.dictionary;
        DictionaryView { terms: d.terms(), rules: linflow_core::text::glossary::display_order(&d.rules()), pending: d.pending() }
    }

    // MARK: notes

    pub fn notes(&self) -> Vec<MeetingNote> {
        self.ctx.notes.list()
    }

    pub fn note(&self, id: &str) -> Option<NoteDetail> {
        let note = self.ctx.notes.load(id)?;
        let segments = self.ctx.notes.transcript_named(id);
        let recording = self.meetings.recording_id().as_deref() == Some(id);
        Some(NoteDetail {
            speakers: notes::speakers(&segments),
            my_notes: self.ctx.notes.notes_text(id),
            summary: self.ctx.notes.summary(id).unwrap_or_default(),
            running_notes: self.ctx.notes.running_notes(id),
            tracker: self.ctx.notes.tracker(id),
            questions: self.ctx.notes.questions(id),
            updates: self.ctx.notes.updates(id),
            has_audio: self.ctx.notes.has_audio(id),
            elapsed: if recording { self.meetings.elapsed().unwrap_or(0.0) } else { note.duration_seconds },
            busy: self.work.busy(id).map(String::from),
            asking: self.work.is_asking(id),
            audio_format: linflow_core::audio_export::preferred_format().ext(),
            recording,
            segments,
            note,
        })
    }

    /// Today's and tomorrow's meetings for the Calendar section, each with the note that
    /// recorded it. Reads the calendar when the last read is stale or `refresh` asks.
    pub fn calendar_day(&self, refresh: bool) -> CalendarView {
        if !self.ctx.settings().calendar_meetings {
            return CalendarView { enabled: false, events: vec![], error: None };
        }
        let (events, error) = self.ctx.calendar.day(refresh);
        let recorded: Vec<(String, String)> = self.ctx.notes.list().into_iter().filter_map(|n| Some((n.calendar?.event_id, n.id))).collect();
        let now = chrono::Utc::now();
        let shown = calendar_view_events(&events, &recorded, now, chrono::Local::now().date_naive());
        CalendarView { enabled: true, events: shown, error }
    }

    pub fn create_note(&self) -> Result<MeetingNote, String> {
        let note = self.ctx.notes.create(&MeetingNote::default_title(chrono::Local::now())).map_err(|e| e.to_string())?;
        self.ctx.emit(Event::Note { event: NoteEvent::Listed });
        Ok(note)
    }

    pub fn start_note(self: &Arc<Self>, id: Option<&str>, app: Option<&str>) -> Result<String, String> {
        self.meetings.start(id, app)
    }

    /// The Calendar section's Start note: a note for calendar event `event_id`, recording now.
    /// John's click is the consent an offer would have asked for.
    pub fn start_calendar_note(self: &Arc<Self>, event_id: &str) -> Result<String, String> {
        if self.meetings.recording_id().is_some() {
            return Err("Another meeting is recording. Stop it first.".into());
        }
        let (events, _) = self.ctx.calendar.day(false);
        let meeting = events.into_iter().find(|e| e.id == event_id).ok_or("That meeting is no longer on your calendar.")?;
        let note = notes::create_for_meeting(&self.ctx, &meeting)?;
        // The call app on the microphone, if it is up, so the note stops when the call ends as
        // an offered one does.
        let app = linflow_platform::mic_users().into_iter().find(|u| linflow_core::meeting::detect::call_app_name(u).is_some());
        self.meetings.start(Some(&note.id), app.as_deref()).inspect_err(|_| {
            // Nothing was recorded into it: the empty note goes rather than sit in the list.
            let _ = self.ctx.notes.delete(&note.id, |_| Err(std::io::Error::other("nothing to keep")));
            self.ctx.emit(Event::Note { event: NoteEvent::Listed });
        })
    }

    pub fn stop_note(self: &Arc<Self>) -> Option<String> {
        self.meetings.stop(false)
    }

    pub fn rename_note(&self, id: &str, title: &str) -> Result<MeetingNote, String> {
        notes::rename(&self.ctx, id, title)
    }

    pub fn tracker(&self, id: &str) -> linflow_core::meeting::tracker::Tracker {
        self.ctx.notes.tracker(id)
    }

    pub fn toggle_tracker(&self, id: &str, item: &str) -> Result<linflow_core::meeting::tracker::Tracker, String> {
        notes::toggle_tracker(&self.ctx, id, item)
    }

    pub fn relabel_speaker(&self, id: &str, from: &str, to: &str) -> Result<(), String> {
        notes::relabel(&self.ctx, id, from, to)
    }

    pub fn save_my_notes(&self, id: &str, text: &str) -> Result<(), String> {
        self.ctx.notes.save_notes_text(id, text).map_err(|e| e.to_string())
    }

    /// Deletes notes to the system's trash (the Mac's Trash, Windows' Recycle Bin) through the
    /// `trash` the app passes, so a mistaken delete can be undone from the Finder or Explorer.
    pub fn delete_notes(&self, ids: &[String], trash: &dyn Fn(&std::path::Path) -> std::io::Result<()>) -> Result<(), String> {
        let recording = self.meetings.recording_id();
        for id in ids {
            if recording.as_deref() == Some(id.as_str()) {
                return Err("Stop the recording first.".into());
            }
            self.ctx.notes.delete(id, trash).map_err(|e| e.to_string())?;
        }
        self.ctx.emit(Event::Note { event: NoteEvent::Listed });
        Ok(())
    }

    pub fn summarize(&self, id: &str) {
        self.work.summarize(id, false);
    }

    pub fn recap(&self, id: &str, minutes: f64) {
        self.work.recap(id, minutes);
    }

    pub fn ask(&self, id: &str, question: &str) {
        self.work.ask(id, question);
    }

    pub fn transcribe_again(&self, id: &str) -> Result<(), String> {
        if self.meetings.recording_id().as_deref() == Some(id) {
            return Err("Stop the recording first.".into());
        }
        self.work.transcribe_from_audio(id, false);
        Ok(())
    }

    /// Why a note's audio can't be saved right now, before the save dialog opens.
    pub fn can_save_audio(&self, id: &str) -> Result<(), String> {
        if self.meetings.recording_id().as_deref() == Some(id) {
            return Err("Stop the recording first.".into());
        }
        if !self.ctx.notes.has_audio(id) {
            return Err("This meeting has no saved audio.".into());
        }
        if self.work.is_saving_audio(id) {
            return Err("This meeting's audio is already being saved.".into());
        }
        Ok(())
    }

    pub fn save_audio(&self, id: &str, to: &std::path::Path, format: linflow_core::audio_export::Format) -> Result<(), String> {
        self.can_save_audio(id)?;
        self.work.save_audio(id, to, format)
    }

    pub fn note_markdown(&self, id: &str) -> Option<String> {
        let note = self.ctx.notes.load(id)?;
        Some(self.ctx.notes.markdown(&note))
    }

    // MARK: toasts

    /// What clicking a toast asked for. Returns a window section to show, if any.
    pub fn toast_action(self: &Arc<Self>, action: ToastAction) -> Option<String> {
        match action {
            ToastAction::OpenDictionary => Some("dictionary".into()),
            ToastAction::AddRule { from, to } => {
                if let Err(e) = self.ctx.dictionary.accept(&from, &to) {
                    log::warn!("could not add {from} => {to}: {e}");
                }
                None
            }
            ToastAction::RecordMeeting { app, .. } => match self.meetings.start(None, Some(&app)) {
                Ok(id) => Some(format!("note:{id}")),
                Err(e) => {
                    self.ctx.toast(Toast::new("Could not start the note", e).warning());
                    None
                }
            },
            ToastAction::KeepRecording => {
                self.detection.keep_recording();
                None
            }
            ToastAction::StopNote => {
                self.detection.keep_recording();
                self.meetings.stop(false).map(|id| format!("note:{id}"))
            }
            ToastAction::RepairAudio => {
                match linflow_core::repair::write_script(&self.ctx.data_dir, cfg!(windows)) {
                    Ok(path) => Some(format!("open:{}", path.display())),
                    Err(e) => {
                        log::error!("audio repair: {e}");
                        None
                    }
                }
            }
            ToastAction::OpenNote { id } => Some(format!("note:{id}")),
            ToastAction::Dismiss => None,
        }
    }
}

/// What the Calendar section shows.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarView {
    /// "Name notes after the calendar meeting" is on.
    pub enabled: bool,
    pub events: Vec<CalendarEventView>,
    /// Why the last read failed, if it did.
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEventView {
    pub id: String,
    pub title: String,
    pub starts_at: chrono::DateTime<chrono::Utc>,
    pub ends_at: chrono::DateTime<chrono::Utc>,
    pub attendees: Vec<linflow_core::meeting::calendar::Attendee>,
    pub video: Option<String>,
    /// The note that recorded it, newest first when there are several.
    pub note_id: Option<String>,
    /// A call now would be tied to this meeting (`meeting_for_call`'s window).
    pub now: bool,
}

/// The events that start on `today` or the day after, in order, each with its note. `recorded`
/// pairs event ids with note ids, newest note first, as the list gives them.
fn calendar_view_events(events: &[linflow_core::meeting::calendar::CalendarEvent], recorded: &[(String, String)], now: chrono::DateTime<chrono::Utc>, today: chrono::NaiveDate) -> Vec<CalendarEventView> {
    use linflow_core::meeting::calendar::EARLY_MINUTES;
    let mut shown: Vec<CalendarEventView> = events
        .iter()
        .filter(|e| {
            let day = e.starts_at.with_timezone(&chrono::Local).date_naive();
            day == today || Some(day) == today.succ_opt()
        })
        .map(|e| CalendarEventView {
            id: e.id.clone(),
            title: e.title.clone(),
            starts_at: e.starts_at,
            ends_at: e.ends_at,
            attendees: e.attendees.clone(),
            video: e.video.clone(),
            note_id: recorded.iter().find(|(ev, _)| *ev == e.id).map(|(_, n)| n.clone()),
            now: e.starts_at - chrono::Duration::minutes(EARLY_MINUTES) <= now && now < e.ends_at,
        })
        .collect();
    shown.sort_by_key(|e| e.starts_at);
    shown
}

#[cfg(test)]
mod calendar_view_tests {
    use super::*;
    use chrono::{Local, TimeZone, Utc};
    use linflow_core::meeting::calendar::CalendarEvent;

    fn local(d: u32, h: u32, m: u32) -> chrono::DateTime<Utc> {
        Local.with_ymd_and_hms(2026, 3, d, h, m, 0).unwrap().with_timezone(&Utc)
    }

    fn ev(id: &str, start: chrono::DateTime<Utc>) -> CalendarEvent {
        CalendarEvent { id: id.into(), title: id.into(), starts_at: start, ends_at: start + chrono::Duration::minutes(30), attendees: vec![], video: None }
    }

    #[test]
    fn today_and_tomorrow_in_order_with_their_notes() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 3, 2).unwrap();
        let events = [ev("late", local(2, 16, 0)), ev("yesterday", local(1, 22, 0)), ev("standup", local(2, 9, 0)), ev("tomorrow", local(3, 9, 0)), ev("later", local(4, 9, 0))];
        let recorded = [("standup".to_string(), "note-2".to_string()), ("standup".to_string(), "note-1".to_string())];
        let shown = calendar_view_events(&events, &recorded, local(2, 9, 5), today);
        let ids: Vec<&str> = shown.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["standup", "late", "tomorrow"]);
        assert_eq!(shown[0].note_id.as_deref(), Some("note-2"), "the newest note");
        assert!(shown[0].now && !shown[1].now && !shown[2].now);
        assert_eq!(shown[1].note_id, None);
    }
}
