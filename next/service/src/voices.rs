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

/// The call audio from the first of `fresh` lines to the last, and the second it starts at: a
/// live pass has only a couple of minutes of new lines, and the whole file is 2 MB a minute.
fn audio_for(path: &std::path::Path, fresh: &[linflow_core::notes::TranscriptSegment]) -> Result<(Vec<f32>, f64), String> {
    let info = linflow_core::wav::info(path).ok_or("the call audio: not a WAV")?;
    if info.bits != 16 || info.channels != 1 {
        return Err("the call audio: not 16-bit mono".into());
    }
    let rate = info.sample_rate as f64;
    let from = fresh.iter().map(|s| s.start).fold(f64::INFINITY, f64::min).max(0.0);
    let to = fresh.iter().map(|s| s.end).fold(0.0, f64::max);
    if to <= from {
        return Ok((Vec::new(), 0.0));
    }
    let first = (from * rate) as u64;
    let frames = info.file_size.saturating_sub(info.data_offset) / 2;
    let count = (((to * rate).ceil() as u64).min(frames)).saturating_sub(first) as usize;
    let audio = linflow_core::wav::read_pcm16_range(path, &info, first, count).map_err(|e| format!("the call audio: {e}"))?;
    Ok((audio, first as f64 / rate))
}

/// One pass at a time, so a live pass that is slow to end can never save over the last one.
static PASS: Mutex<()> = Mutex::new(());

/// One pass over a note: groups its Others lines by voice, names them, and saves `voices.json`.
/// `last` is the pass after the whole-file transcript, the only one the voiceprints learn from,
/// and only the first time for a note. `wanted` is asked before a live pass saves: once the
/// recording has stopped its result is dropped, since the last pass is the one that counts.
pub fn run(ctx: &Context, id: &str, last: bool, budget: Duration, cache: &mut Cache, wanted: &(dyn Fn() -> bool + Sync)) -> Result<NoteVoices, String> {
    if !ctx.settings().voice_id {
        return Err("voice ID is off".into());
    }
    let m = speaker_model()?;
    let _one = PASS.lock().unwrap_or_else(|e| e.into_inner());
    let started = Instant::now();
    let segments = ctx.notes.transcript(id);
    let fresh: Vec<_> = segments.iter().filter(|s| !cache.contains_key(&key(s.start, s.end))).cloned().collect();
    let (audio, from) = audio_for(&ctx.notes.folder(id).join("audio-system.wav"), &fresh)?;
    let deadline = started + budget;
    for l in voices::lines_of(&fresh, &audio, from, &m, &|| Instant::now() < deadline && (last || wanted())) {
        cache.insert(key(l.start, l.end), l.vector);
    }
    drop(audio);
    let lines: Vec<Line> = segments.iter().filter_map(|s| Some(Line { start: s.start, end: s.end, vector: cache.get(&key(s.start, s.end))?.clone() })).collect();
    let glances = ctx.notes.glances(id);
    let note = ctx.notes.load(id);
    let invited: Vec<String> = note.as_ref().and_then(|n| n.calendar.as_ref()).map(|c| c.attendees.iter().map(|a| a.label()).collect()).unwrap_or_default();
    let me = glances.iter().find_map(|g| g.me.clone());
    let people = voices::people_on_call(&glances, &invited, me.as_deref());
    let prints = library();
    let mut placed = voices::place(&lines, &glances, &people, &prints, model::MODEL_NAME);
    // Names John gave voices in this note before stay given, over the window's and voiceprints'.
    let before = ctx.notes.voices(id);
    if let Some(before) = &before {
        voices::keep_johns(&mut placed, before);
    }
    if !last && !wanted() {
        return Err("the recording stopped; the last pass names the voices".into());
    }
    let learned_before = before.is_some_and(|b| b.learned);
    placed.learned = last || learned_before;
    ctx.notes.save_voices(id, &placed).map_err(|e| e.to_string())?;
    if last && !learned_before {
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
    // Only the voices John named now: the rest taught the voiceprints after the call.
    let only = NoteVoices { voices: which.iter().map(|v| nv.voices[*v].clone()).collect(), lines: Vec::new(), ..nv.clone() };
    let learned = voices::learn(&prints, &only, &chrono::Local::now().format("%Y-%m-%d").to_string());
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

    /// A live pass reads only the audio its new lines need, and says where that audio starts.
    #[test]
    fn a_pass_reads_only_the_audio_of_its_new_lines() {
        let dir = std::env::temp_dir().join(format!("linflow-voices-audio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("audio-system.wav");
        // 10 s at 16 kHz, each sample its own second (as a level), so the part read can be told.
        let samples: Vec<f32> = (0..160_000).map(|i| (i / 16_000) as f32 / 100.0).collect();
        linflow_core::wav::write(&path, &samples, 16_000).unwrap();
        let seg = |s: f64, e: f64| linflow_core::notes::TranscriptSegment::new(s, e, "Others", "words");
        let (audio, from) = super::audio_for(&path, &[seg(4.0, 5.5), seg(6.0, 8.0)]).unwrap();
        assert_eq!(from, 4.0);
        assert_eq!(audio.len(), 4 * 16_000, "seconds 4 to 8 only");
        assert!((audio[0] - 0.04).abs() < 0.001 && (audio[audio.len() - 1] - 0.07).abs() < 0.001);
        // Lines past the end of the file so far read what there is; no new lines read nothing.
        assert_eq!(super::audio_for(&path, &[seg(9.0, 12.0)]).unwrap().0.len(), 16_000);
        assert!(super::audio_for(&path, &[]).unwrap().0.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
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
