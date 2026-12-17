//! The day's calendar, read with the `gws` command (Google Workspace CLI) when a call starts.
//!
//! Lin Flow holds no Google credentials of its own: `gws` is already signed in on the computer,
//! and Lin Flow only runs it. The events stay in memory; a note keeps only the meeting it
//! recorded. Titles and names never go in the log, which sessions read.

use linflow_core::meeting::calendar::{self, CalendarEvent};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A read this fresh is used as is: a meeting moved in the last few minutes is rare, and each
/// read is a round trip to Google.
const FRESH: Duration = Duration::from_secs(5 * 60);
/// After a failed read, wait this long before trying again, so a signed-out `gws` is not run
/// every two seconds through a call.
const RETRY: Duration = Duration::from_secs(10 * 60);
const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Default)]
struct State {
    events: Vec<CalendarEvent>,
    read_at: Option<Instant>,
    failed_at: Option<Instant>,
    reading: bool,
}

#[derive(Default)]
pub struct Calendar {
    state: Mutex<State>,
}

impl Calendar {
    /// Starts a read in the background unless the last one is fresh, one is under way, or the
    /// last one failed a short while ago. A call app holding the microphone calls this, so the
    /// events are in by the time the offer to record shows, eight seconds later.
    pub fn refresh(self: &Arc<Self>) {
        {
            let mut s = self.state.lock().unwrap();
            let recent = |t: Option<Instant>, d: Duration| t.is_some_and(|t| t.elapsed() < d);
            if s.reading || recent(s.read_at, FRESH) || recent(s.failed_at, RETRY) {
                return;
            }
            s.reading = true;
        }
        let me = self.clone();
        let spawned = std::thread::Builder::new().name("linflow.calendar".into()).spawn(move || {
            let result = read_google();
            let mut s = me.state.lock().unwrap();
            s.reading = false;
            match result {
                Ok(events) => {
                    log::info!("calendar: read {} timed events", events.len());
                    s.events = events;
                    s.read_at = Some(Instant::now());
                    s.failed_at = None;
                }
                Err(e) => {
                    log::warn!("calendar: {e}");
                    s.failed_at = Some(Instant::now());
                }
            }
        });
        if spawned.is_err() {
            self.state.lock().unwrap().reading = false;
        }
    }

    /// The day's events for the Calendar section: the last read when it is fresh and `force` is
    /// false, otherwise a read now, which takes a second or two. A failed read keeps showing the
    /// last good one, with the error.
    pub fn day(&self, force: bool) -> (Vec<CalendarEvent>, Option<String>) {
        {
            let s = self.state.lock().unwrap();
            if !force && s.read_at.is_some_and(|t| t.elapsed() < FRESH) {
                return (s.events.clone(), None);
            }
        }
        let result = read_google();
        let mut s = self.state.lock().unwrap();
        match result {
            Ok(events) => {
                s.events = events;
                s.read_at = Some(Instant::now());
                s.failed_at = None;
                (s.events.clone(), None)
            }
            Err(e) => {
                log::warn!("calendar: {e}");
                s.failed_at = Some(Instant::now());
                (s.events.clone(), Some(e))
            }
        }
    }

    /// The meeting a call in `app` (a name `detect` gives) is right now, from the last read.
    pub fn meeting_for_call(&self, app: &str) -> Option<CalendarEvent> {
        let s = self.state.lock().unwrap();
        calendar::meeting_for_call(&s.events, chrono::Utc::now(), app).cloned()
    }

    /// Tests and the CLI hand over events instead of reading Google.
    pub fn set_events(&self, events: Vec<CalendarEvent>) {
        let mut s = self.state.lock().unwrap();
        s.events = events;
        s.read_at = Some(Instant::now());
    }
}

/// `gws` from Homebrew. An app opened from the Finder gets no shell PATH, so the usual places
/// are looked in first.
fn gws() -> Option<PathBuf> {
    let known = KNOWN_GWS.iter().map(PathBuf::from);
    let on_path = std::env::var_os("PATH").into_iter().flat_map(|p| std::env::split_paths(&p).flat_map(|d| GWS_NAMES.iter().map(move |n| d.join(n))).collect::<Vec<_>>());
    known.chain(on_path).find(|p| p.is_file())
}

#[cfg(not(windows))]
const KNOWN_GWS: &[&str] = &["/opt/homebrew/bin/gws", "/usr/local/bin/gws"];
#[cfg(not(windows))]
const GWS_NAMES: &[&str] = &["gws"];
/// npm on Windows puts three launchers side by side: `gws` (a shell script for Git Bash), `gws.cmd`
/// and `gws.ps1`. Only the `.cmd` can be started as a program; the bare one failed with "%1 is not
/// a valid Win32 application" (2026-12-16).
#[cfg(windows)]
const KNOWN_GWS: &[&str] = &[];
#[cfg(windows)]
const GWS_NAMES: &[&str] = &["gws.exe", "gws.cmd"];

/// Where Node lives on a Mac. `gws` is a Node script (`#!/usr/bin/env node`), and an app started
/// at login gets launchd's PATH (/usr/bin:/bin:/usr/sbin:/sbin), so on 2026-12-09 every read
/// failed with "env: node: No such file or directory" until these were added for gws alone.
#[cfg(not(windows))]
const NODE_DIRS: &[&str] = &["/opt/homebrew/opt/node@24/bin", "/opt/homebrew/bin", "/usr/local/bin"];
/// Windows starts apps with the user's PATH, which has Node on it.
#[cfg(windows)]
const NODE_DIRS: &[&str] = &[];

/// The PATH gws runs with: the Node folders first, then the app's own, each folder once. The
/// app's own PATH and the rest of the computer are left as they are.
fn child_path(inherited: Option<&std::ffi::OsStr>) -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = NODE_DIRS.iter().map(PathBuf::from).collect();
    for d in inherited.map(|p| std::env::split_paths(p).collect::<Vec<_>>()).unwrap_or_default() {
        if !d.as_os_str().is_empty() && !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

/// The primary calendar's timed events from the start of today (or twelve hours back, if that
/// is earlier) to the end of tomorrow: a call matches against the hours around now, and the
/// Calendar section shows today and tomorrow.
pub fn read_google() -> Result<Vec<CalendarEvent>, String> {
    use chrono::{Local, SecondsFormat, TimeZone, Utc};
    let gws = gws().ok_or("the gws command is not installed")?;
    let now = Utc::now();
    let midnight = Local.from_local_datetime(&Local::now().date_naive().and_hms_opt(0, 0, 0).unwrap()).earliest().map(|t| t.with_timezone(&Utc)).unwrap_or(now);
    let from = midnight.min(now - chrono::Duration::hours(12));
    let to = midnight + chrono::Duration::days(2);
    let params = serde_json::json!({
        "calendarId": "primary",
        "timeMin": from.to_rfc3339_opts(SecondsFormat::Secs, true),
        "timeMax": to.to_rfc3339_opts(SecondsFormat::Secs, true),
        "singleEvents": true,
        "orderBy": "startTime",
        "maxResults": 250,
    });
    let mut child = Command::new(gws)
        .args(["calendar", "events", "list", "--params", &params.to_string()])
        .env("PATH", child_path(std::env::var_os("PATH").as_deref()))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run gws: {e}"))?;
    // Read both pipes on their own threads, so a long answer cannot fill a pipe and stall gws.
    let pipe = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut out = String::new();
            if let Some(mut r) = r {
                let _ = r.read_to_string(&mut out);
            }
            out
        })
    };
    let stdout = pipe(child.stdout.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
    let stderr = pipe(child.stderr.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("gws took longer than {} s", TIMEOUT.as_secs()));
            }
            Err(e) => return Err(format!("gws: {e}")),
        }
    };
    let (out, err) = (stdout.join().unwrap_or_default(), stderr.join().unwrap_or_default());
    if !status.success() {
        // Its error says what is wrong (signed out, no access) and holds no event.
        let why = err.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("no message");
        return Err(format!("gws failed ({status}): {}", why.chars().take(200).collect::<String>()));
    }
    calendar::parse_google(&out)
}

// Both tests are about a Unix PATH.
#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn gws_finds_node_after_a_login_launch() {
        // launchd's PATH: no Homebrew, so `env node` failed.
        let login = child_path(Some(OsStr::new("/usr/bin:/bin:/usr/sbin:/sbin")));
        assert_eq!(login, "/opt/homebrew/opt/node@24/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin");
        // A shell's PATH keeps its own folders, each once.
        let shell = child_path(Some(OsStr::new("/Users/x/bin:/opt/homebrew/bin::/usr/bin")));
        assert_eq!(shell, "/opt/homebrew/opt/node@24/bin:/opt/homebrew/bin:/usr/local/bin:/Users/x/bin:/usr/bin");
        assert_eq!(child_path(None), "/opt/homebrew/opt/node@24/bin:/opt/homebrew/bin:/usr/local/bin");
    }

    /// The real case on this Mac: gws under launchd's PATH. Skips where gws is not installed.
    #[cfg(target_os = "macos")]
    #[test]
    fn gws_runs_under_the_login_path() {
        let Some(gws) = gws() else { return };
        let out = Command::new(gws).arg("--version").env("PATH", child_path(Some(OsStr::new("/usr/bin:/bin:/usr/sbin:/sbin")))).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!err.contains("node: No such file"), "{err}");
    }
}
