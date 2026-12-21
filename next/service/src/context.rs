//! What every part of the service shares: the data folder's stores, the settings, the speech
//! model, the network, and the way out to the window.

use crate::dictionary::Dictionary;
use crate::engine::EngineSlot;
use crate::events::{Event, Sink, Toast};
use linflow_core::history::History;
use linflow_core::hotkey::{Hotkey, Platform};
use linflow_core::net::{Transport, Ureq};
use linflow_core::notes::NotesStore;
use linflow_core::settings::{Settings, SettingsFile};
use linflow_platform::Sound;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub struct Context {
    pub data_dir: PathBuf,
    pub events: Sink,
    pub settings: Mutex<SettingsFile>,
    pub dictionary: Dictionary,
    pub history: History,
    pub notes: NotesStore,
    pub engine: Arc<EngineSlot>,
    pub net: Arc<dyn Transport>,
    /// The day's meetings, read when a call starts.
    pub calendar: Arc<crate::calendar::Calendar>,
}

/// The talk key when none is set. Beside the installed Lin Flow, which answers to Fn on the Mac
/// and Left Ctrl + Left Alt on Windows, Lin Flow Next must answer to something else or both
/// would dictate at once: Right Option on the Mac, Right Alt on Windows (John, 2026-10-23: until
/// cut-over). From cutover, when this app takes over the "Lin Flow" folder, the defaults are the
/// installed app's again.
pub fn default_hotkey() -> Hotkey {
    default_hotkey_for(Platform::current(), linflow_core::paths::APP_FOLDER)
}

fn default_hotkey_for(p: Platform, app_folder: &str) -> Hotkey {
    if app_folder == "Lin Flow Next" {
        return Hotkey::parse("rightOption", p).unwrap_or_else(|| Hotkey::default_for(p));
    }
    Hotkey::default_for(p)
}

impl Context {
    pub fn new(data_dir: PathBuf, events: Sink) -> Arc<Context> {
        let _ = std::fs::create_dir_all(&data_dir);
        Arc::new(Context {
            settings: Mutex::new(SettingsFile::load(&data_dir.join("settings.json"))),
            dictionary: Dictionary::new(&data_dir, events.clone()),
            history: History::new(&data_dir),
            notes: NotesStore::new(&data_dir),
            engine: Arc::new(EngineSlot::default()),
            net: Arc::new(Ureq),
            calendar: Arc::default(),
            data_dir,
            events,
        })
    }

    pub fn settings(&self) -> Settings {
        self.settings.lock().map(|s| s.values.clone()).unwrap_or_default()
    }

    /// Changes the settings, saves them, and tells the window.
    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) {
        if let Ok(mut file) = self.settings.lock() {
            change(&mut file.values);
            if let Err(e) = file.save() {
                log::warn!("settings: could not save: {e}");
            }
        }
        self.emit(Event::SettingsChanged);
    }

    pub fn hotkey(&self) -> Hotkey {
        let raw = self.settings().hotkey;
        if raw.is_empty() {
            default_hotkey()
        } else {
            Hotkey::load(&raw, Platform::current())
        }
    }

    /// The second talk key, if one is set and it is not the first again.
    pub fn second_hotkey(&self) -> Option<Hotkey> {
        let raw = self.settings().second_hotkey;
        Hotkey::parse(&raw, Platform::current()).filter(|h| *h != self.hotkey())
    }

    /// Every talk key the listener watches.
    pub fn hotkeys(&self) -> Vec<Hotkey> {
        std::iter::once(self.hotkey()).chain(self.second_hotkey()).collect()
    }

    pub fn emit(&self, event: Event) {
        (self.events)(event);
    }

    pub fn toast(&self, toast: Toast) {
        self.emit(Event::Toast { toast });
    }

    pub fn sound(&self, sound: Sound) {
        if self.settings().sounds {
            linflow_platform::play_sound(sound);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beside_the_installed_app_the_talk_key_is_right_option() {
        for p in [Platform::Mac, Platform::Windows] {
            let key = default_hotkey_for(p, "Lin Flow Next");
            assert_eq!(key.raw_value(p), "rightOption", "{p:?}");
            assert_ne!(key, Hotkey::default_for(p), "{p:?}: the installed app's key would dictate twice");
        }
        assert_eq!(default_hotkey_for(Platform::Mac, "Lin Flow Next").label(Platform::Mac), "Right Option");
        assert_eq!(default_hotkey_for(Platform::Windows, "Lin Flow Next").label(Platform::Windows), "Right Alt");
    }

    #[test]
    fn from_cutover_the_talk_key_is_the_installed_apps() {
        for p in [Platform::Mac, Platform::Windows] {
            assert_eq!(default_hotkey_for(p, "Lin Flow"), Hotkey::default_for(p), "{p:?}");
        }
    }

    #[test]
    fn this_build_runs_beside_the_installed_app() {
        if option_env!("LINFLOW_APP_FOLDER").is_none() {
            assert_eq!(linflow_core::paths::APP_FOLDER, "Lin Flow Next", "cut-over changes this, the talk key and the fleet together");
        }
    }
}
