//! Knowing which calendar meeting a call is, so its note is named after the meeting and knows who
//! was invited.
//!
//! Zoom titles its call window "Zoom Meeting" whatever the topic, so `title` can only name Teams
//! calls, and every Zoom note kept its date name. The calendar knows the name: a call app that
//! opens the microphone while a meeting is starting or under way is most likely that meeting.
//! This half has no clock, no network and no process: the service hands over the events as the
//! calendar gave them and the time, and this says which one the call is.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A call that opens the microphone this long before a meeting's start is that meeting: people
/// join early.
pub const EARLY_MINUTES: i64 = 10;
/// Names kept in a note's prompt heading; a company all-hands lists hundreds.
pub const HEADING_NAMES: usize = 15;

/// One timed event from the calendar.
#[derive(Clone, Debug, PartialEq)]
pub struct CalendarEvent {
    pub id: String,
    pub title: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    /// Everyone invited but John, rooms left out.
    pub attendees: Vec<Attendee>,
    /// The call service its link points at ("Zoom", "Teams", "Meet", "Webex"), if any.
    pub video: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Attendee {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub email: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub organizer: bool,
}

impl Attendee {
    /// The name to show or prompt with: the calendar's name, else the address before the @ made
    /// into a name ("pat.lee" is "Pat Lee"), so a summary never credits someone by address.
    pub fn label(&self) -> String {
        match self.name.as_deref().map(str::trim) {
            Some(n) if !n.is_empty() => n.to_string(),
            _ => {
                let local = self.email.split('@').next().unwrap_or(&self.email);
                let words: Vec<String> = local
                    .split(['.', '_', '-'])
                    .filter(|w| !w.is_empty())
                    .map(|w| {
                        let mut c = w.chars();
                        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
                    })
                    .collect();
                if words.is_empty() { local.to_string() } else { words.join(" ") }
            }
        }
    }
}

/// What a note keeps of the calendar meeting it recorded, in note.json as `calendar`. The join
/// link is left out: Zoom's carries the meeting's passcode.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarMeeting {
    pub event_id: String,
    pub title: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    #[serde(default)]
    pub attendees: Vec<Attendee>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<String>,
}

impl From<&CalendarEvent> for CalendarMeeting {
    fn from(e: &CalendarEvent) -> Self {
        CalendarMeeting { event_id: e.id.clone(), title: e.title.clone(), starts_at: e.starts_at, ends_at: e.ends_at, attendees: e.attendees.clone(), video: e.video.clone() }
    }
}

impl CalendarMeeting {
    /// "With: Pat Lee, Sam Roe and 3 more", for the model's prompts, or None with nobody invited.
    pub fn with_line(&self) -> Option<String> {
        if self.attendees.is_empty() {
            return None;
        }
        let names: Vec<String> = self.attendees.iter().take(HEADING_NAMES).map(Attendee::label).collect();
        let more = self.attendees.len().saturating_sub(HEADING_NAMES);
        Some(match (more, self.one_on_one()) {
            (_, Some(who)) => format!("With: {who} (a one-on-one, so \"Others\" is {who})"),
            (0, None) => format!("With: {}", names.join(", ")),
            (more, None) => format!("With: {} and {more} more", names.join(", ")),
        })
    }

    /// The other person in a one-on-one, the one case where "Others" is someone known.
    pub fn one_on_one(&self) -> Option<String> {
        match self.attendees.as_slice() {
            [only] => Some(only.label()),
            _ => None,
        }
    }
}

/// The call service a join link or a location points at.
pub fn video_service(text: &str) -> Option<&'static str> {
    let t = text.to_lowercase();
    if t.contains("zoom.us/") || t.contains("zoomgov.com/") {
        Some("Zoom")
    } else if t.contains("teams.microsoft.com/") || t.contains("teams.live.com/") {
        Some("Teams")
    } else if t.contains("meet.google.com/") {
        Some("Meet")
    } else if t.contains("webex.com/") {
        Some("Webex")
    } else {
        None
    }
}

/// Whether a call in `app` (a name `detect` gives) fits a meeting held on `video`. Meet runs in a
/// browser, and any service can be joined from one.
fn fits(app: &str, video: &str) -> bool {
    const BROWSERS: &[&str] = &["Chrome", "Edge", "Safari", "Firefox", "Arc", "Brave"];
    app == video || BROWSERS.contains(&app)
}

/// The meeting a call in `app` is, at `now`: an event starting within `EARLY_MINUTES` or under
/// way that has someone else invited or a call link, since a block John holds for himself is not
/// a call. When meetings overlap, one whose link fits the app wins, then one with any link, then
/// the one whose start is nearest.
pub fn meeting_for_call<'a>(events: &'a [CalendarEvent], now: DateTime<Utc>, app: &str) -> Option<&'a CalendarEvent> {
    events
        .iter()
        .filter(|e| e.starts_at - Duration::minutes(EARLY_MINUTES) <= now && now < e.ends_at)
        .filter(|e| !e.attendees.is_empty() || e.video.is_some())
        .max_by_key(|e| (e.video.as_deref().is_some_and(|v| fits(app, v)), e.video.is_some(), -(e.starts_at - now).num_seconds().abs()))
}

/// Google Calendar's `events.list` answer, as JSON, into the timed meetings John has not
/// declined. All-day events, out-of-office, focus time and working-location blocks are not calls.
pub fn parse_google(json: &str) -> Result<Vec<CalendarEvent>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("not the calendar's JSON: {e}"))?;
    let items = v.get("items").and_then(Value::as_array).ok_or("no items in the calendar's answer")?;
    Ok(items.iter().filter_map(google_event).collect())
}

fn google_event(e: &Value) -> Option<CalendarEvent> {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    if s(e, "status").as_deref() == Some("cancelled") {
        return None;
    }
    if !matches!(s(e, "eventType").as_deref(), None | Some("default") | Some("fromGmail")) {
        return None;
    }
    let at = |k: &str| -> Option<DateTime<Utc>> { DateTime::parse_from_rfc3339(e.get(k)?.get("dateTime")?.as_str()?).ok().map(|d| d.with_timezone(&Utc)) };
    let (starts_at, ends_at) = (at("start")?, at("end")?);
    let title = s(e, "summary").map(|t| t.trim().to_string()).filter(|t| !t.is_empty())?;
    let mut attendees = vec![];
    for a in e.get("attendees").and_then(Value::as_array).into_iter().flatten() {
        let yes = |k: &str| a.get(k).and_then(Value::as_bool).unwrap_or(false);
        if yes("self") {
            if s(a, "responseStatus").as_deref() == Some("declined") {
                return None;
            }
            continue;
        }
        if yes("resource") {
            continue;
        }
        let Some(email) = s(a, "email") else { continue };
        attendees.push(Attendee { name: s(a, "displayName").filter(|n| !n.trim().is_empty()), email, organizer: yes("organizer") });
    }
    let links = e
        .get("conferenceData")
        .and_then(|c| c.get("entryPoints"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| s(p, "uri"))
        .chain(["hangoutLink", "location", "description"].iter().filter_map(|k| s(e, k)));
    let video = links.into_iter().find_map(|l| video_service(&l)).map(str::to_string);
    Some(CalendarEvent { id: s(e, "id")?, title, starts_at, ends_at, attendees, video })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 3, 2, h, m, 0).unwrap()
    }

    fn event(id: &str, start: (u32, u32), end: (u32, u32), people: usize, video: Option<&str>) -> CalendarEvent {
        CalendarEvent {
            id: id.into(),
            title: format!("Event {id}"),
            starts_at: at(start.0, start.1),
            ends_at: at(end.0, end.1),
            attendees: (0..people).map(|i| Attendee { name: None, email: format!("person{i}@example.com"), organizer: false }).collect(),
            video: video.map(str::to_string),
        }
    }

    // An invented day: a stand-up on Zoom, a lunch block, a Meet review overlapping a Zoom sync.
    const GOOGLE: &str = r#"{"items": [
      {"id": "allday", "summary": "Offsite", "start": {"date": "2026-03-02"}, "end": {"date": "2026-03-03"}, "eventType": "default"},
      {"id": "standup", "summary": " Garden Stand-up ", "status": "confirmed", "eventType": "default",
       "start": {"dateTime": "2026-03-02T09:00:00-08:00"}, "end": {"dateTime": "2026-03-02T09:30:00-08:00"},
       "attendees": [
         {"email": "me@example.com", "self": true, "responseStatus": "accepted"},
         {"email": "pat@example.com", "displayName": "Pat Lee", "organizer": true, "responseStatus": "accepted"},
         {"email": "sam@example.com", "responseStatus": "needsAction"},
         {"email": "room-4@resource.example.com", "resource": true}],
       "conferenceData": {"entryPoints": [{"entryPointType": "video", "uri": "https://example.zoom.us/j/12345678901?pwd=secret"},
                                          {"entryPointType": "phone", "uri": "tel:+1-555-0100"}]}},
      {"id": "focus", "summary": "Focus", "eventType": "focusTime",
       "start": {"dateTime": "2026-03-02T10:00:00-08:00"}, "end": {"dateTime": "2026-03-02T11:00:00-08:00"}},
      {"id": "declined", "summary": "Optional sync",
       "start": {"dateTime": "2026-03-02T09:00:00-08:00"}, "end": {"dateTime": "2026-03-02T09:30:00-08:00"},
       "attendees": [{"email": "me@example.com", "self": true, "responseStatus": "declined"}, {"email": "pat@example.com"}]},
      {"id": "gone", "summary": "Moved", "status": "cancelled",
       "start": {"dateTime": "2026-03-02T09:00:00-08:00"}, "end": {"dateTime": "2026-03-02T09:30:00-08:00"}},
      {"id": "review", "summary": "Design review", "location": "https://meet.google.com/abc-defg-hij",
       "start": {"dateTime": "2026-03-02T12:00:00-08:00"}, "end": {"dateTime": "2026-03-02T13:00:00-08:00"}},
      {"id": "notitle", "start": {"dateTime": "2026-03-02T14:00:00-08:00"}, "end": {"dateTime": "2026-03-02T15:00:00-08:00"}}
    ]}"#;

    #[test]
    fn google_events_become_meetings() {
        let events = parse_google(GOOGLE).unwrap();
        let ids: Vec<&str> = events.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["standup", "review"], "all-day, focus time, declined, cancelled and untitled are not calls");
        let s = &events[0];
        assert_eq!(s.title, "Garden Stand-up");
        assert_eq!(s.starts_at, at(17, 0));
        assert_eq!(s.ends_at, at(17, 30));
        assert_eq!(s.video.as_deref(), Some("Zoom"));
        assert_eq!(
            s.attendees,
            vec![
                Attendee { name: Some("Pat Lee".into()), email: "pat@example.com".into(), organizer: true },
                Attendee { name: None, email: "sam@example.com".into(), organizer: false },
            ],
            "John and the room are left out"
        );
        assert_eq!(events[1].video.as_deref(), Some("Meet"), "a link in the location counts");
        assert!(parse_google("not json").is_err());
        assert!(parse_google("{}").is_err());
    }

    #[test]
    fn the_call_is_the_meeting_under_way_or_about_to_start() {
        let day = [event("standup", (9, 0), (9, 30), 2, Some("Zoom")), event("review", (11, 0), (12, 0), 3, None)];
        assert_eq!(meeting_for_call(&day, at(8, 49), "Zoom"), None, "eleven minutes early is not this meeting");
        assert_eq!(meeting_for_call(&day, at(8, 50), "Zoom").map(|e| e.id.as_str()), Some("standup"));
        assert_eq!(meeting_for_call(&day, at(9, 29), "Zoom").map(|e| e.id.as_str()), Some("standup"));
        assert_eq!(meeting_for_call(&day, at(9, 30), "Zoom"), None, "over at its end");
        assert_eq!(meeting_for_call(&day, at(10, 15), "Zoom"), None, "no meeting, no name");
        assert_eq!(meeting_for_call(&day, at(11, 5), "Zoom").map(|e| e.id.as_str()), Some("review"), "a meeting with no link still has its people");
        assert_eq!(meeting_for_call(&[], at(9, 0), "Zoom"), None);
    }

    #[test]
    fn a_block_john_holds_alone_is_not_a_call() {
        let day = [event("lunch", (12, 0), (13, 0), 0, None)];
        assert_eq!(meeting_for_call(&day, at(12, 10), "Zoom"), None);
        let solo_link = [event("office-hours", (12, 0), (13, 0), 0, Some("Zoom"))];
        assert_eq!(meeting_for_call(&solo_link, at(12, 10), "Zoom").map(|e| e.id.as_str()), Some("office-hours"), "a link means a call");
    }

    #[test]
    fn overlapping_meetings_go_to_the_one_the_call_fits() {
        let day = [event("sync", (9, 0), (10, 0), 4, Some("Zoom")), event("review", (9, 0), (10, 0), 4, Some("Meet")), event("hold", (9, 0), (10, 0), 4, None)];
        assert_eq!(meeting_for_call(&day, at(9, 5), "Zoom").map(|e| e.id.as_str()), Some("sync"));
        let meet_first = [day[1].clone(), day[2].clone(), day[0].clone()];
        assert_eq!(meeting_for_call(&meet_first, at(9, 5), "Zoom").map(|e| e.id.as_str()), Some("sync"), "order does not matter");
        // A browser could be any of them: the one with a link and the nearest start.
        let staggered = [event("early", (8, 30), (10, 0), 4, None), event("now", (9, 0), (10, 0), 4, Some("Meet"))];
        assert_eq!(meeting_for_call(&staggered, at(9, 2), "Chrome").map(|e| e.id.as_str()), Some("now"));
        // With no links at all, the nearest start: the call that just began, not the one running long.
        let plain = [event("long", (8, 0), (10, 0), 4, None), event("next", (9, 0), (9, 30), 4, None)];
        assert_eq!(meeting_for_call(&plain, at(8, 58), "Zoom").map(|e| e.id.as_str()), Some("next"));
    }

    #[test]
    fn the_prompt_heading_names_who_was_invited() {
        let mut m = CalendarMeeting::from(&event("x", (9, 0), (9, 30), 2, Some("Zoom")));
        m.attendees[0].name = Some("Pat Lee".into());
        assert_eq!(m.with_line().as_deref(), Some("With: Pat Lee, Person1"));
        let big = CalendarMeeting::from(&event("all", (9, 0), (10, 0), 20, None));
        assert!(big.with_line().unwrap().ends_with("Person14 and 5 more"));
        assert_eq!(CalendarMeeting::from(&event("solo", (9, 0), (10, 0), 0, Some("Zoom"))).with_line(), None);
    }

    #[test]
    fn the_saved_meeting_reads_back_and_keeps_no_link() {
        let m = CalendarMeeting::from(&parse_google(GOOGLE).unwrap()[0]);
        let json = serde_json::to_string(&m).unwrap();
        assert!(!json.contains("pwd") && !json.contains("zoom.us"), "{json}");
        assert!(json.contains("\"startsAt\"") && json.contains("\"eventId\""), "{json}");
        assert_eq!(serde_json::from_str::<CalendarMeeting>(&json).unwrap(), m);
    }

    #[test]
    fn links_name_their_service() {
        assert_eq!(video_service("Join: https://example.zoom.us/j/123"), Some("Zoom"));
        assert_eq!(video_service("https://teams.microsoft.com/l/meetup-join/x"), Some("Teams"));
        assert_eq!(video_service("meet.google.com/abc"), Some("Meet"));
        assert_eq!(video_service("Room 4, second floor"), None);
    }

    #[test]
    fn an_attendee_without_a_name_is_named_from_the_address_not_by_it() {
        let a = |email: &str| Attendee { name: None, email: email.into(), organizer: false };
        assert_eq!(a("pat.lee@example.com").label(), "Pat Lee");
        assert_eq!(a("j_roe@example.com").label(), "J Roe");
        assert_eq!(a("sam@example.com").label(), "Sam");
        assert_eq!(Attendee { name: Some(" Pat Lee ".into()), email: "x@example.com".into(), organizer: false }.label(), "Pat Lee");
    }

    #[test]
    fn in_a_one_on_one_others_is_the_one_person_invited() {
        let mut m = CalendarMeeting::from(&event("1:1", (14, 0), (14, 30), 1, Some("Zoom")));
        m.attendees[0].email = "pat.lee@example.com".into();
        assert_eq!(m.one_on_one().as_deref(), Some("Pat Lee"));
        assert_eq!(m.with_line().as_deref(), Some("With: Pat Lee (a one-on-one, so \"Others\" is Pat Lee)"));
        assert_eq!(CalendarMeeting::from(&event("trio", (9, 0), (10, 0), 2, Some("Zoom"))).one_on_one(), None);
    }
}
