//! Core Audio calls that can hang for good. On 2026-10-07 three device switches in 16 s, as
//! AirPods came out, left a microphone start stuck inside the HAL, and the Swift app's meeting
//! recorder froze with it: no audio written, no watchdog, no log, for seven minutes. Starting or
//! stopping a capture source therefore runs on a thread of its own with a deadline. One that
//! misses it is left behind on that thread, and the caller (the dictation thread, the meeting's
//! io thread) carries on. A hung device costs a thread, never a take or a meeting.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long a start may take before it is given up on.
pub const START_LIMIT: Duration = Duration::from_secs(5);
/// How long a stop may take. A healthy one takes milliseconds.
pub const STOP_LIMIT: Duration = Duration::from_secs(2);

/// Runs `start` on its own thread and waits up to `limit` for it. A start that answers late is
/// dropped on its own thread, so a device that finally opens after the caller gave up is closed
/// again rather than left running.
pub fn start_within<T: Send + 'static>(what: &str, limit: Duration, start: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    let (tx, rx) = mpsc::channel::<Result<T, String>>();
    let abandoned = Arc::new(Mutex::new(false));
    let late = abandoned.clone();
    let name = what.to_string();
    std::thread::Builder::new()
        .name("linflow.audio-start".into())
        .spawn(move || {
            let result = start();
            // Decided and sent under the lock, so the caller either takes the result or has
            // already given up on it.
            let guard = late.lock().unwrap_or_else(|e| e.into_inner());
            if *guard {
                drop(guard);
                if result.is_ok() {
                    log::warn!("{name} started after it was given up on; stopping it");
                }
                drop(result);
            } else {
                let _ = tx.send(result);
            }
        })
        .map_err(|e| e.to_string())?;
    match rx.recv_timeout(limit) {
        Ok(result) => result,
        Err(_) => {
            let mut gave_up = abandoned.lock().unwrap_or_else(|e| e.into_inner());
            // It may have answered between the timeout and the lock.
            if let Ok(result) = rx.try_recv() {
                return result;
            }
            *gave_up = true;
            log::error!("{what} did not start within {} s; it is left behind", limit.as_secs());
            Err(format!("The {what} did not start within {} seconds.", limit.as_secs()))
        }
    }
}

type Stop = Box<dyn FnOnce() + Send>;

/// Runs `stop` on its own thread and waits up to `limit` for it. Returns whether it finished; one
/// that did not keeps its thread, and the caller goes on without it.
pub fn stop_within(what: &str, limit: Duration, stop: impl FnOnce() + Send + 'static) -> bool {
    let (tx, rx) = mpsc::channel::<()>();
    // Shared so a thread that cannot be made still lets the stop run here, blocking but whole.
    let job: Arc<Mutex<Option<Stop>>> = Arc::new(Mutex::new(Some(Box::new(stop))));
    let theirs = job.clone();
    let spawned = std::thread::Builder::new().name("linflow.audio-stop".into()).spawn(move || {
        if let Some(stop) = theirs.lock().ok().and_then(|mut j| j.take()) {
            stop();
        }
        let _ = tx.send(());
    });
    if spawned.is_err() {
        if let Some(stop) = job.lock().ok().and_then(|mut j| j.take()) {
            stop();
        }
        return true;
    }
    match rx.recv_timeout(limit) {
        Ok(()) => true,
        Err(_) => {
            log::error!("{what} did not stop within {} s; it is left behind", limit.as_secs());
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    /// Counts its drops, to see what was closed.
    struct Device(Arc<AtomicUsize>);
    impl Drop for Device {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    const SHORT: Duration = Duration::from_millis(100);

    #[test]
    fn a_quick_start_is_handed_back() {
        let dropped = Arc::new(AtomicUsize::new(0));
        let d = dropped.clone();
        let device = start_within("test device", SHORT, move || Ok(Device(d))).unwrap();
        assert_eq!(dropped.load(Ordering::SeqCst), 0);
        drop(device);
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
        assert_eq!(start_within::<()>("test device", SHORT, || Err("no microphone".into())), Err("no microphone".into()));
    }

    #[test]
    fn a_hung_start_is_given_up_on_and_closed_when_it_answers() {
        let dropped = Arc::new(AtomicUsize::new(0));
        let d = dropped.clone();
        let (release, wait) = mpsc::channel::<()>();
        let t = Instant::now();
        let result = start_within("test device", SHORT, move || {
            let _ = wait.recv();
            Ok(Device(d))
        });
        assert!(result.is_err());
        assert!(t.elapsed() < Duration::from_secs(2), "the caller waited on the hung start");
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while dropped.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(dropped.load(Ordering::SeqCst), 1, "the late device was left running");
    }

    #[test]
    fn a_hung_stop_is_left_behind() {
        assert!(stop_within("test device", SHORT, || {}));
        let (release, wait) = mpsc::channel::<()>();
        let t = Instant::now();
        assert!(!stop_within("test device", SHORT, move || {
            let _ = wait.recv();
        }));
        assert!(t.elapsed() < Duration::from_secs(2), "the caller waited on the hung stop");
        let _ = release.send(());
    }
}
