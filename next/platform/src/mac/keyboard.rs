//! Borrows the keyboard from the app in front for a moment, for a remote desktop paste:
//! `linflow_core::remote` says why Windows App needs it.
//!
//! An invisible panel that never activates Lin Flow becomes the key window, so the app in front
//! stays in front, as under Spotlight, while its own window loses the keyboard. Taking the panel
//! away gives the keyboard back to that window. AppKit windows belong to the main thread and a
//! paste runs on the dictation thread, so each step is queued there and waited for.

use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel};
use objc2::{msg_send, sel};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

#[repr(C)]
struct DispatchQueue {
    _private: [u8; 0],
}

extern "C" {
    static _dispatch_main_q: DispatchQueue;
    fn dispatch_async_f(queue: *const DispatchQueue, context: *mut c_void, work: extern "C" fn(*mut c_void));
}

const NON_ACTIVATING_PANEL: usize = 1 << 7;
const BACKING_BUFFERED: usize = 2;
const STATUS_WINDOW_LEVEL: isize = 25;
// canJoinAllSpaces, stationary, ignoresCycle, fullScreenAuxiliary
const BEHAVIOR: usize = 1 << 0 | 1 << 4 | 1 << 6 | 1 << 8;
/// The main thread is normally free at once. Without a run loop, as in the CLI, it never is.
const MAIN_THREAD_WAIT: Duration = Duration::from_millis(500);

const QUEUED: u8 = 0;
const STARTED: u8 = 1;
const GIVEN_UP: u8 = 2;

struct Step {
    work: fn() -> bool,
    state: Arc<AtomicU8>,
    done: SyncSender<bool>,
}

fn claim(state: &AtomicU8, to: u8) -> bool {
    state.compare_exchange(QUEUED, to, Ordering::SeqCst, Ordering::SeqCst).is_ok()
}

extern "C" fn run(context: *mut c_void) {
    let step = unsafe { Box::from_raw(context as *mut Step) };
    if claim(&step.state, STARTED) {
        let _ = step.done.send((step.work)());
    }
}

/// Runs `work` on the main thread. None when the main thread did not get to it in time, and then
/// it never runs: a panel that came up late would keep the keyboard.
fn on_main(work: fn() -> bool) -> Option<bool> {
    let state = Arc::new(AtomicU8::new(QUEUED));
    let (done, result) = sync_channel(1);
    let step = Box::new(Step { work, state: state.clone(), done });
    unsafe { dispatch_async_f(&_dispatch_main_q, Box::into_raw(step) as *mut c_void, run) };
    if let Ok(answer) = result.recv_timeout(MAIN_THREAD_WAIT) {
        return Some(answer);
    }
    if claim(&state, GIVEN_UP) {
        return None;
    }
    result.recv().ok()
}

extern "C" fn yes(_this: &AnyObject, _sel: Sel) -> Bool {
    Bool::YES
}

/// The panel, made once and kept. Main thread only.
fn panel() -> Option<*mut AnyObject> {
    static PANEL: OnceLock<Option<usize>> = OnceLock::new();
    let made = PANEL.get_or_init(|| unsafe {
        // A borderless window refuses the keyboard unless its class says otherwise.
        let mut builder = ClassBuilder::new(c"LinFlowKeyboardPanel", AnyClass::get(c"NSPanel")?)?;
        builder.add_method(sel!(canBecomeKeyWindow), yes as extern "C" fn(_, _) -> _);
        let class = builder.register();
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
        let new: *mut AnyObject = msg_send![class, alloc];
        let panel: *mut AnyObject =
            msg_send![new, initWithContentRect: frame, styleMask: NON_ACTIVATING_PANEL, backing: BACKING_BUFFERED, defer: false];
        if panel.is_null() {
            return None;
        }
        let _: () = msg_send![panel, setReleasedWhenClosed: false];
        let _: () = msg_send![panel, setAlphaValue: 0.0f64];
        let _: () = msg_send![panel, setIgnoresMouseEvents: true];
        let _: () = msg_send![panel, setHidesOnDeactivate: false];
        let _: () = msg_send![panel, setLevel: STATUS_WINDOW_LEVEL];
        let _: () = msg_send![panel, setCollectionBehavior: BEHAVIOR];
        Some(panel as usize)
    });
    made.map(|p| p as *mut AnyObject)
}

fn take() -> bool {
    let Some(panel) = panel() else { return false };
    let key: Bool = unsafe {
        let _: () = msg_send![panel, makeKeyAndOrderFront: std::ptr::null::<AnyObject>()];
        msg_send![panel, isKeyWindow]
    };
    if !key.as_bool() {
        give_back();
    }
    key.as_bool()
}

fn give_back() -> bool {
    if let Some(panel) = panel() {
        let _: () = unsafe { msg_send![panel, orderOut: std::ptr::null::<AnyObject>()] };
    }
    true
}

/// Takes the keyboard. False if it could not, and then nothing changed.
pub fn borrow() -> bool {
    on_main(take).unwrap_or(false)
}

/// Gives the keyboard back to the app in front, and returns once the panel is gone. It is queued
/// behind the `borrow` that worked, so a main thread that has turned busy only delays it.
pub fn give_back_now() {
    let (done, gone) = sync_channel(1);
    let step = Box::new(Step { work: give_back, state: Arc::new(AtomicU8::new(QUEUED)), done });
    unsafe { dispatch_async_f(&_dispatch_main_q, Box::into_raw(step) as *mut c_void, run) };
    let _ = gone.recv();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The test runner's main thread has no run loop, like the CLI's.
    #[test]
    fn a_busy_main_thread_is_given_up_on() {
        assert_eq!(on_main(|| panic!("ran after it was given up on")), None);
    }
}
