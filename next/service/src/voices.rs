//! Telling the voices in "Others" apart (`linflow_core::meeting::voices`), wired to the app: the
//! speaker model fetched once and checked, a pass every few minutes while a meeting records, a
//! last pass once the audio is transcribed whole, and the voiceprints of people named clearly kept
//! in the app's folder. Everything here runs on this Mac; a failure only leaves names as they were.

use crate::context::Context;
use linflow_core::meeting::voices::{self, Line, NoteVoices, Print};
use linflow_core::voice::{self as model, SpeakerModel};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long one pass may embed lines before it stops and places what it has.
pub const FINAL_BUDGET: Duration = Duration::from_secs(90);
pub const LIVE_BUDGET: Duration = Duration::from_secs(30);
/// How often the voices are placed again while a meeting records.
pub const LIVE_EVERY: Duration = Duration::from_secs(120);

fn model_path() -> PathBuf {
    linflow_core::paths::models_dir().join(model::MODEL_FILE)
}

fn library_path() -> PathBuf {
    linflow_core::paths::data_dir().join(voices::LIBRARY_FILE)
}

static LOADED: OnceLock<Mutex<Option<Arc<SpeakerModel>>>> = OnceLock::new();

/// The speaker model, fetched the first time and checked against its checksum.
pub fn speaker_model() -> Result<Arc<SpeakerModel>, String> {
    let slot = LOADED.get_or_init(|| Mutex::new(None));
    let mut slot = slot.lock().unwrap();
    if let Some(m) = slot.as_ref() {
        return Ok(m.clone());
    }
    let path = model_path();
    if path.exists() && !model::file_matches(&path) {
        log::error!("voices: the speaker model on disk is not the expected file, fetching it again");
        let _ = std::fs::remove_file(&path);
    }
    if !path.exists() {
        log::info!("voices: fetching the speaker model ({}, 27 MB)", model::MODEL_FILE);
        let _ = std::fs::create_dir_all(linflow_core::paths::models_dir());
        let part = path.with_extension("onnx.part");
        linflow_core::net::download(model::MODEL_URL, &part, &mut |_| {}, &|| true).map_err(|e| format!("the speaker model did not download: {e}"))?;
        if !model::file_matches(&part) {
            let _ = std::fs::remove_file(&part);
            return Err("the speaker model download was not the expected file".into());
        }
        std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
    }
    let m = Arc::new(SpeakerModel::load(&path)?);
    *slot = Some(m.clone());
    Ok(m)
}

/// The speaker model only if it can be had now, without the network or a wait: already loaded,
/// or checked on disk and loaded. None while another pass holds it (downloading, say) and when it
/// was never fetched. For the whole-file transcript, which must never wait on voice ID.
pub fn speaker_model_if_ready() -> Option<Arc<SpeakerModel>> {
    let slot = LOADED.get_or_init(|| Mutex::new(None));
    let mut slot = slot.try_lock().ok()?;
    if let Some(m) = slot.as_ref() {
        return Some(m.clone());
    }
    let path = model_path();
    if !model::file_matches(&path) {
        return None;
    }
    let m = Arc::new(SpeakerModel::load(&path).ok()?);
    *slot = Some(m.clone());
    Some(m)
}

pub fn library() -> Vec<Print> {
    std::fs::read_to_string(library_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_library(prints: &[Print]) {
    let Ok(text) = serde_json::to_string(prints) else { return };
    if let Err(e) = linflow_core::fsutil::write_atomic(&library_path(), text.as_bytes()) {
        log::warn!("voices: could not save the voiceprints: {e}");
    }
}

/// Voices already worked out for lines, by (start, end) in milliseconds, so a live pass only
/// embeds the lines that are new since the last one.
pub type Cache = HashMap<(i64, i64), Vec<f32>>;

fn key(start: f64, end: f64) -> (i64, i64) {
    ((start * 1000.0).round() as i64, (end * 1000.0).round() as i64)
}

/// One pass over a note: groups its Others lines by voice, names them, and saves `voices.json`.
/// `last` is the pass after the whole-file transcript, the only one the voiceprints learn from.
pub fn run(ctx: &Context, id: &str, last: bool, budget: Duration, cache: &mut Cache) -> Result<NoteVoices, String> {
    if !ctx.settings().voice_id {
        return Err("voice ID is off".into());
    }
    let started = Instant::now();
    let m = speaker_model()?;
    let segments = ctx.notes.transcript(id);
    let audio = linflow_core::wav::read_pcm16(&ctx.notes.folder(id).join("audio-system.wav")).map_err(|e| format!("the call audio: {e}"))?;
    let fresh: Vec<_> = segments.iter().filter(|s| !cache.contains_key(&key(s.start, s.end))).cloned().collect();
    let deadline = started + budget;
    for l in voices::lines_of(&fresh, &audio, &m, &|| Instant::now() < deadline) {
        cache.insert(key(l.start, l.end), l.vector);
    }
    let lines: Vec<Line> = segments.iter().filter_map(|s| Some(Line { start: s.start, end: s.end, vector: cache.get(&key(s.start, s.end))?.clone() })).collect();
    let glances = ctx.notes.glances(id);
    let note = ctx.notes.load(id);
    let invited: Vec<String> = note.as_ref().and_then(|n| n.calendar.as_ref()).map(|c| c.attendees.iter().map(|a| a.label()).collect()).unwrap_or_default();
    let me = glances.iter().find_map(|g| g.me.clone());
    let people = voices::people_on_call(&glances, &invited, me.as_deref());
    let prints = library();
    let mut placed = voices::place(&lines, &glances, &people, &prints, model::MODEL_NAME);
    // Names John gave voices in this note before stay given, over the window's and voiceprints'.
    if let Some(before) = ctx.notes.voices(id) {
        voices::keep_johns(&mut placed, &before);
    }
    ctx.notes.save_voices(id, &placed).map_err(|e| e.to_string())?;
    if last {
        save_library(&voices::learn(&prints, &placed, &chrono::Local::now().format("%Y-%m-%d").to_string()));
    }
    let named = placed.voices.iter().filter(|v| v.name.is_some()).count();
    let lines_named = placed.lines.iter().filter(|l| placed.voices[l.2].name.is_some()).count();
    log::info!(
        "voices: {} voices, {named} named ({} by voiceprint), {lines_named} of {} lines, in {:.1} s{}",
        placed.voices.len(),
        placed.voices.iter().filter(|v| v.how.as_deref() == Some("voiceprint")).count(),
        placed.lines.len(),
        started.elapsed().as_secs_f64(),
        if last { "" } else { " (live)" }
    );
    Ok(placed)
}

/// John renamed a speaker in a note: the voices shown that way take the name, and the
/// voiceprints learn it.
pub fn renamed(ctx: &Context, id: &str, from: &str, to: &str) {
    let Some(mut nv) = ctx.notes.voices(id) else { return };
    let which = nv.shown_as(from);
    if which.is_empty() {
        return;
    }
    voices::rename(&mut nv, from, to);
    let prints = library();
    let learned = voices::learn(&prints, &nv, &chrono::Local::now().format("%Y-%m-%d").to_string());
    for v in which {
        nv.voices[v].how = Some("john".into());
    }
    if ctx.notes.save_voices(id, &nv).is_ok() {
        save_library(&learned);
        log::info!("voices: John named a voice in a note; the voiceprints learned it");
    }
}

/// Forgets every voiceprint.
pub fn forget_all() {
    let _ = std::fs::remove_file(library_path());
}

#[cfg(test)]
mod tests {
    /// With no model on disk the transcript's check gives up at once, and never fetches it.
    #[test]
    fn the_transcript_never_waits_for_the_speaker_model() {
        if super::model_path().exists() {
            return;
        }
        let t = std::time::Instant::now();
        assert!(super::speaker_model_if_ready().is_none());
        assert!(t.elapsed() < std::time::Duration::from_millis(500));
        assert!(!super::model_path().exists() && !super::model_path().with_extension("onnx.part").exists(), "nothing was downloaded");
    }

    /// Fetches the real model into the data folder and checks it: run with LINFLOW_NET_TESTS=1
    /// and LINFLOW_DATA_DIR set to a throwaway folder.
    #[test]
    fn the_speaker_model_is_fetched_checked_and_loaded() {
        if std::env::var("LINFLOW_NET_TESTS").is_err() {
            return;
        }
        let m = super::speaker_model().expect("model");
        assert!(super::model_path().exists());
        assert!(m.embed(&vec![0.01f32; 32_000]).is_some());
    }
}
