//! Watches which apps hold the microphone and turns what the core's `MeetingDetector` says into
//! toasts: an offer to record when a call starts, a countdown when the call it was recording
//! ends, and alarms when one side of a recording goes silent.

use crate::context::Context;
use crate::events::{Event, Toast, ToastAction};
use linflow_core::meeting::calendar::CalendarEvent;
use linflow_core::meeting::detect::call_app_name;
use crate::meeting::Meetings;
use linflow_core::meeting::detect::{Event as Detected, MeetingDetector, Observation, Tuning};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often the microphone's users are read.
pub const POLL: Duration = Duration::from_secs(2);

pub struct Detection {
    ctx: Arc<Context>,
    meetings: Arc<Meetings>,
    /// When the note for a call that ended stops, unless John keeps it going.
    stop_at: Mutex<Option<(Instant, String)>>,
    /// The offer to record that is waiting for an answer: its toast and the call app it is for.
    offer: Mutex<Option<(u64, String)>>,
}

impl Detection {
    pub fn start(ctx: Arc<Context>, meetings: Arc<Meetings>) -> Arc<Detection> {
        let d = Arc::new(Detection { ctx, meetings, stop_at: Mutex::new(None), offer: Mutex::new(None) });
        let me = d.clone();
        std::thread::Builder::new().name("linflow.detect".into()).spawn(move || me.run()).expect("detect thread");
        d
    }

    /// The "Keep recording" button on the call-ended toast.
    pub fn keep_recording(&self) {
        if self.stop_at.lock().unwrap().take().is_some() {
            log::info!("detect: keeping the note recording after the call ended");
        }
    }

    fn run(self: Arc<Self>) {
        let mut detector = MeetingDetector::new(Tuning::default());
        let clock = Instant::now();
        loop {
            std::thread::sleep(POLL);
            // A countdown that ran out stops the note it was for.
            let due = {
                let mut slot = self.stop_at.lock().unwrap();
                match slot.as_ref() {
                    Some((at, id)) if Instant::now() >= *at => {
                        let id = id.clone();
                        *slot = None;
                        Some(id)
                    }
                    _ => None,
                }
            };
            if let Some(id) = due {
                if self.meetings.recording_id().as_deref() == Some(id.as_str()) {
                    log::info!("detect: the call ended; stopping the note");
                    self.meetings.stop(false);
                }
            }
            let recording = self.meetings.observed();
            if recording.is_none() {
                *self.stop_at.lock().unwrap() = None;
            }
            let mic_users = linflow_platform::mic_users();
            // An offer waiting for an answer goes once a note records or the call app lets go.
            let withdrawn = {
                let mut slot = self.offer.lock().unwrap();
                match slot.as_ref() {
                    Some((id, app)) if !offer_stands(app, &mic_users, recording.is_some()) => {
                        let id = *id;
                        *slot = None;
                        Some(id)
                    }
                    _ => None,
                }
            };
            if let Some(id) = withdrawn {
                self.ctx.emit(Event::ToastWithdrawn { id });
            }
            // A call app on the microphone: read the calendar now, so it is in by the offer.
            let calendar = self.ctx.settings().calendar_meetings;
            if calendar && mic_users.iter().any(|u| call_app_name(u).is_some()) {
                self.ctx.calendar.refresh();
            }
            // A call during a calendar meeting with a video link is expected: offered at once.
            let calendar_meeting = calendar
                && mic_users.iter().filter_map(|u| call_app_name(u)).any(|name| self.ctx.calendar.meeting_for_call(name).is_some_and(|m| m.video.is_some()));
            if recording.is_some() {
                self.meetings.saw_on_mic(&mic_users);
            }
            let observation = Observation { at: clock.elapsed().as_secs_f64(), mic_users, recording, calendar_meeting };
            for event in detector.observe(&observation) {
                self.handle(event);
            }
        }
    }

    fn handle(&self, event: Detected) {
        log::info!("detect: {event:?}");
        match event {
            Detected::OfferToRecord { app, name } => {
                let settings = self.ctx.settings();
                let meeting = settings.calendar_meetings.then(|| self.ctx.calendar.meeting_for_call(&name)).flatten();
                match (meeting, settings.record_calendar_meetings) {
                    (Some(m), true) => match self.meetings.start(None, Some(&app)) {
                        Ok(id) => {
                            log::info!("detect: recording the calendar meeting on {name} without asking, as set");
                            self.ctx.toast(
                                Toast::new(format!("Recording {}", m.title), format!("{name} joined a meeting on your calendar. Click to open the note."))
                                    .seconds(12.0)
                                    .on_click(ToastAction::OpenNote { id })
                                    .button("Stop", ToastAction::StopNote),
                            );
                        }
                        Err(e) => self.ctx.toast(Toast::new("Could not start the note", e).warning()),
                    },
                    _ if !settings.offer_meeting_notes => {}
                    (meeting, _) => {
                        let toast = offer_toast(&app, &name, meeting.as_ref());
                        if toast.seconds == 0.0 {
                            *self.offer.lock().unwrap() = Some((toast.id, app.clone()));
                        }
                        self.ctx.toast(toast);
                    }
                }
            }
            Detected::CallEnded { app: _, name, grace } => {
                let Some(id) = self.meetings.recording_id() else { return };
                *self.stop_at.lock().unwrap() = Some((Instant::now() + Duration::from_secs_f64(grace), id));
                self.ctx.toast(
                    Toast::new(format!("{name} let go of the microphone"), format!("The call looks over. The note stops in {} seconds.", grace as u32))
                        .seconds(grace)
                        .on_click(ToastAction::StopNote)
                        .button("Keep recording", ToastAction::KeepRecording),
                );
            }
            Detected::LongSilence { minutes } => {
                self.ctx.toast(Toast::new(format!("Nobody has spoken for {minutes} minutes"), "Click to stop the meeting note.").seconds(30.0).on_click(ToastAction::StopNote));
            }
            Detected::MicrophoneDead => {
                self.ctx.toast(
                    Toast::new("Your microphone is sending silence", "Check that it is not muted. The call's side keeps recording.").warning().seconds(15.0),
                );
            }
            Detected::CallAudioMissing => {
                let output = linflow_platform::mic::default_output_name().unwrap_or_else(|| "the speakers".into());
                self.ctx.toast(
                    Toast::new("Nothing is coming from the call", format!("Lin Flow hears you but not the others. Check that the call plays through {output}.")).warning().seconds(15.0),
                );
            }
        }
    }
}

/// The offer to record a call. During a calendar meeting it waits for an answer: on 2026-12-08
/// the 11:00 review's offer showed for its 20 seconds while John was joining, went, and the note
/// started two minutes late by hand. Recording still waits for his click: the offer is where he
/// agrees to record, and everyone on the call has to know.
fn offer_toast(app: &str, name: &str, meeting: Option<&CalendarEvent>) -> Toast {
    let record = ToastAction::RecordMeeting { app: app.into(), name: name.into() };
    match meeting {
        Some(m) => Toast::new(format!("{} on {name}", m.title), "Record a meeting note? Click to start.").until_answered().on_click(record).button("Not now", ToastAction::Dismiss),
        None => Toast::new(format!("{name} is using the microphone"), "Record a meeting note? Click to start.").seconds(20.0).on_click(record),
    }
}

/// Whether an offer for `app` still applies: no note is recording and the app holds the microphone.
fn offer_stands(app: &str, mic_users: &[String], recording: bool) -> bool {
    !recording && mic_users.iter().any(|u| u.eq_ignore_ascii_case(app))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meeting() -> CalendarEvent {
        let at = chrono::Utc::now();
        CalendarEvent { id: "e".into(), title: "Review".into(), starts_at: at, ends_at: at, attendees: vec![], video: Some("Zoom".into()) }
    }

    #[test]
    fn a_calendar_meetings_offer_waits_for_an_answer_and_still_asks() {
        let t = offer_toast("us.zoom.xos", "Zoom", Some(&meeting()));
        assert_eq!(t.seconds, 0.0, "stays up until answered");
        assert_eq!(t.title, "Review on Zoom");
        assert_eq!(t.action, Some(ToastAction::RecordMeeting { app: "us.zoom.xos".into(), name: "Zoom".into() }), "recording waits for the click");
        assert_eq!(t.button, Some(("Not now".into(), ToastAction::Dismiss)));
        let plain = offer_toast("us.zoom.xos", "Zoom", None);
        assert_eq!(plain.seconds, 20.0, "a call off the calendar is offered as before");
    }

    #[test]
    fn an_offer_is_withdrawn_once_a_note_records_or_the_call_lets_go() {
        let zoom = vec!["us.zoom.xos".to_string()];
        assert!(offer_stands("us.zoom.xos", &zoom, false));
        assert!(!offer_stands("us.zoom.xos", &zoom, true), "a note started another way");
        assert!(!offer_stands("us.zoom.xos", &[], false), "the call ended unanswered");
    }
}
