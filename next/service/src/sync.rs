//! The shared dictionary, on one worker thread every ten minutes. Nothing happens until
//! `sync.env` is in the data folder, and Lin Flow Next's folder is its own, so it never syncs as
//! the installed app's computer. A cut-over build (`paths::APP_FOLDER` is "Lin Flow", the Mac
//! from 2026-10-23) opens the installed app's folder and syncs as that computer, in its place.
//! The shared word totals that ran here too were removed on 2026-12-16 (John: only the shared
//! dictionary matters); the `daily_totals` table in Supabase is left as it was, unread.

use crate::context::Context;
use crate::events::Event;
use linflow_core::sync::dictionary::{self, Files};
use linflow_core::sync::{SyncConfig, FILE_NAME};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const EVERY: Duration = Duration::from_secs(600);

pub struct Sync {
    ctx: Arc<Context>,
    status: Mutex<String>,
}

/// This computer's name, for a sync.env that does not give one.
pub fn device_name() -> String {
    linflow_platform::computer_name()
}

impl Sync {
    pub fn start(ctx: Arc<Context>) -> Arc<Sync> {
        let s = Arc::new(Sync { ctx, status: Mutex::new("Off: no sync.env in the data folder.".into()) });
        let me = s.clone();
        std::thread::Builder::new()
            .name("linflow.sync".into())
            .spawn(move || {
                // A moment after launch, so the model and the window come first.
                std::thread::sleep(Duration::from_secs(20));
                loop {
                    me.run();
                    std::thread::sleep(EVERY);
                }
            })
            .expect("sync thread");
        s
    }

    pub fn status(&self) -> String {
        self.status.lock().unwrap().clone()
    }

    /// Tells the window only when the line changes: the off line is set again every ten minutes.
    fn set_status(&self, text: String) {
        let mut status = self.status.lock().unwrap();
        if *status == text {
            return;
        }
        *status = text.clone();
        drop(status);
        self.ctx.emit(Event::Sync { status: text });
    }

    fn run(&self) {
        let (config, problem) = SyncConfig::read(&self.ctx.data_dir.join(FILE_NAME), &device_name());
        let Some(config) = config else {
            // No file is the normal state of a computer that was never set up; a file taken away
            // turns the line in Settings back to off instead of leaving the last "On as".
            self.set_status(match problem {
                Some(p) => format!("Off: {p}"),
                None => "Off: no sync.env in the data folder.".into(),
            });
            return;
        };
        let now = chrono::Utc::now();
        match dictionary::sync(&config, &Files::in_dir(&self.ctx.data_dir), self.ctx.net.as_ref(), now) {
            Ok(report) => {
                for line in &report.lines {
                    log::info!("{line}");
                }
                if report.files_changed {
                    self.ctx.emit(Event::DictionaryChanged);
                }
                self.set_status(format!("On as {}. Last synced {}.", config.device, now.with_timezone(&chrono::Local).format("%-I:%M %p")));
            }
            Err(e) => {
                log::warn!("{e}");
                self.set_status(format!("On as {}, but the last sync failed: {e}", config.device));
            }
        }
    }
}
