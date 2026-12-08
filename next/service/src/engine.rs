//! The one loaded speech model, shared by dictation, the live meeting transcript and the pass
//! over a recording. Each takes it for one piece of audio at a time, so a dictation waits at most
//! one meeting segment, never a whole meeting.

use linflow_core::audio::SAMPLE_RATE;
use linflow_core::meeting::Recognizer;
use linflow_core::models::{self, EngineKind};
use linflow_core::settings::Settings;
use linflow_core::text::glossary;
use linflow_engine::{Engine, EngineError, Options, Transcription};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long the model may sit unused before a press of the talk key warms it again. Under memory
/// pressure macOS swaps an idle model out; the first take after a long break then waited 2 to 4 s
/// to page it back in (log, 2026-11 to 2026-12), against 0.15 s warm.
pub const WARM_AFTER_IDLE: Duration = Duration::from_secs(120);

#[derive(Default)]
pub struct EngineSlot {
    engine: Mutex<Option<Box<dyn Engine>>>,
    last_used: Mutex<Option<Instant>>,
}

impl EngineSlot {
    pub fn is_loaded(&self) -> bool {
        self.engine.lock().map(|e| e.is_some()).unwrap_or(false)
    }

    pub fn set(&self, engine: Option<Box<dyn Engine>>) {
        if let Ok(mut slot) = self.engine.lock() {
            *slot = engine;
        }
        self.touch();
    }

    fn touch(&self) {
        if let Ok(mut t) = self.last_used.lock() {
            *t = Some(Instant::now());
        }
    }

    /// Whether the model has gone unused for longer than `idle` since it was loaded or last ran.
    pub fn idle_for(&self, idle: Duration) -> bool {
        self.last_used.lock().map(|t| t.is_none_or(|t| t.elapsed() >= idle)).unwrap_or(false)
    }

    /// Runs the silent warm-up pass, so a model swapped out while idle is paged back in while
    /// John is still talking. Skipped when something else holds the model: it is in use, so warm.
    /// Returns how long the pass took, or None when it was skipped.
    pub fn warm(&self, settings: &Settings, terms: &[String]) -> Option<Duration> {
        let mut slot = self.engine.try_lock().ok()?;
        let engine = slot.as_mut()?;
        let start = Instant::now();
        let _ = engine.transcribe(&silence(), &warm_options(settings, terms));
        drop(slot);
        self.touch();
        Some(start.elapsed())
    }

    /// The model's id and kind, when one is loaded.
    pub fn describe(&self) -> Option<(String, EngineKind)> {
        let slot = self.engine.lock().ok()?;
        slot.as_ref().map(|e| (e.model_id(), e.kind()))
    }

    pub fn transcribe(&self, samples: &[f32], options: &Options) -> Result<(Transcription, String, EngineKind), EngineError> {
        let mut slot = self.engine.lock().map_err(|_| EngineError::Unavailable("the speech model is unavailable".into()))?;
        let engine = slot.as_mut().ok_or_else(|| EngineError::Unavailable("The speech model is still loading.".into()))?;
        let t = engine.transcribe(samples, options);
        let (id, kind) = (engine.model_id(), engine.kind());
        drop(slot);
        self.touch();
        Ok((t?, id, kind))
    }
}

/// Decoding options from the settings and the dictionary, as the Mac builds them.
pub fn options(settings: &Settings, terms: &[String]) -> Options {
    Options {
        language: settings.language.clone(),
        beam_size: settings.beam_size.clamp(1, 8),
        vad_model: if settings.use_vad { models::vad_model_path() } else { None },
        initial_prompt: Some(glossary::initial_prompt(terms)),
        temperature_fallback: settings.temperature_fallback,
        ..Options::default()
    }
}

/// Loads a model and pays the first inference's set-up cost now rather than on the first
/// dictation. VAD is off for the warm-up, or Whisper skips the encoder on silence and warms
/// nothing.
pub fn load_warm(path: &Path, settings: &Settings, terms: &[String]) -> Result<Box<dyn Engine>, EngineError> {
    let mut engine = linflow_engine::load(path)?;
    let _ = engine.transcribe(&silence(), &warm_options(settings, terms));
    Ok(engine)
}

fn silence() -> Vec<f32> {
    vec![0.0; SAMPLE_RATE as usize * 3 / 2]
}

fn warm_options(settings: &Settings, terms: &[String]) -> Options {
    let mut warm = options(settings, terms);
    warm.vad_model = None;
    warm
}

/// The slot as a recognizer for the meeting passes, taking the model one piece at a time.
pub struct SlotRecognizer {
    pub slot: Arc<EngineSlot>,
    pub options: Options,
}

impl Recognizer for SlotRecognizer {
    fn recognize(&mut self, samples: &[f32]) -> Result<String, String> {
        self.slot.transcribe(samples, &self.options).map(|(t, _, _)| t.text).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_slot_counts_as_idle_and_warms_nothing() {
        let slot = EngineSlot::default();
        assert!(slot.idle_for(WARM_AFTER_IDLE));
        assert!(slot.warm(&Settings::default(), &[]).is_none());
    }

    #[test]
    fn a_slot_just_used_is_not_idle() {
        let slot = EngineSlot::default();
        slot.set(None);
        assert!(!slot.idle_for(WARM_AFTER_IDLE));
        assert!(slot.idle_for(Duration::ZERO));
    }
}
