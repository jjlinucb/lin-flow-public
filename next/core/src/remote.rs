//! Remote desktop apps. A dictation pasted into Windows App (a remote session on a Windows
//! computer) has to arrive as Control+V pressed the long way, real Control key-down, V,
//! Control key-up, because the remote side follows modifier keys by their own events and a
//! V that only carries the Command flag reaches it as a bare "v".
//!
//! Windows App tells the far side about a new clipboard only when one of its windows gains
//! keyboard focus. It has no timer and no other trigger. The far side fetches the text at its
//! first paste and keeps that copy until it is told of another, so a second dictation into a
//! window that never lost focus pasted the first one again however long the paste waited
//! (2026-12-22: three clipboard changes with Windows App in front, and it read none of them).
//! So `paste` borrows the keyboard, writes the text, and hands the keyboard back, which is the
//! focus change Windows App announces on. The wait after it is only the network trip.
//!
//! Windows App is built in. Others (Parsec, a VNC viewer, Jump Desktop) are added by bundle id
//! in `remote-apps.txt` in the data folder, one per line, with `#` comments. A number after the
//! id is the wait in milliseconds before the paste, for a slow connection:
//!
//! ```text
//! tv.parsec.www
//! com.realvnc.vncviewer 600
//! ```
//!
//! The file is read on every paste, so a change needs no restart.

use std::path::Path;
use std::time::Duration;

pub const FILE: &str = "remote-apps.txt";

/// Windows App, which was Microsoft Remote Desktop.
pub const BUILT_IN: [&str; 1] = ["com.microsoft.rdc.macos"];

/// How long a local paste leaves the dictation on the clipboard before John's own goes back.
pub const LOCAL_RESTORE: Duration = Duration::from_millis(400);
/// How long a remote app gets to tell the far side about the new clipboard before the paste.
pub const REMOTE_WAIT: Duration = Duration::from_millis(1000);
/// A remote app reads the clipboard when the far side asks for it, a network round trip after
/// the paste, so the dictation stays this long.
pub const REMOTE_RESTORE: Duration = Duration::from_secs(3);

/// How to paste into the app in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Paste {
    /// A remote desktop: Control+V with real key events instead of Command+V.
    pub remote: bool,
    /// Between putting the text on the clipboard and pressing the paste key.
    pub wait: Duration,
    /// Between pressing the paste key and putting John's clipboard back.
    pub restore_after: Duration,
}

impl Paste {
    pub const LOCAL: Paste = Paste { remote: false, wait: Duration::ZERO, restore_after: LOCAL_RESTORE };
    pub const REMOTE: Paste = Paste { remote: true, wait: REMOTE_WAIT, restore_after: REMOTE_RESTORE };
}

/// What a remote paste does to the Mac, so the order of it can be tested without one.
pub trait Desk {
    /// Takes the keyboard from the app in front without bringing Lin Flow forward. False if it
    /// could not.
    fn borrow_keyboard(&mut self) -> bool;
    /// Hands it back to the app in front, and returns once it is handed over.
    fn return_keyboard(&mut self);
    /// Puts the dictation on the clipboard and returns the change count that left.
    fn write(&mut self) -> isize;
    fn change_count(&self) -> isize;
    fn press_paste(&mut self);
    fn sleep(&mut self, time: Duration);
}

/// How long a change of keyboard gets to reach the app in front, before the write and again
/// after the return. Losing the keyboard makes Windows App put a copy John made in the remote
/// session on the Mac's clipboard, which must land before the dictation does. Getting it back
/// took about 40 ms, and a paste key pressed sooner would miss the app, whatever its wait.
pub const KEYBOARD_SETTLE: Duration = Duration::from_millis(60);
/// Writes of one dictation: a second when something else reached the clipboard during the wait.
const WRITES: usize = 2;

/// How a remote paste went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sent {
    /// The change count of the dictation on the clipboard.
    pub ours: isize,
    /// The remote app lost the keyboard and got it back, so it announced the dictation.
    pub announced: bool,
}

/// Puts the dictation on the clipboard, makes the remote app announce it, waits, and pastes.
pub fn paste(desk: &mut impl Desk, wait: Duration) -> Sent {
    let mut sent = Sent { ours: 0, announced: false };
    for _ in 0..WRITES {
        sent.announced = desk.borrow_keyboard();
        if sent.announced {
            desk.sleep(KEYBOARD_SETTLE);
        }
        sent.ours = desk.write();
        if sent.announced {
            desk.return_keyboard();
            desk.sleep(KEYBOARD_SETTLE);
        }
        desk.sleep(wait);
        if desk.change_count() == sent.ours {
            break;
        }
    }
    desk.press_paste();
    sent
}

/// The remote desktop apps: the built-in ones and those in `remote-apps.txt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteApps {
    /// Lowercase bundle id, and its own wait if the file gave one.
    apps: Vec<(String, Option<Duration>)>,
}

impl RemoteApps {
    /// The built-in apps plus the lines of a `remote-apps.txt`.
    pub fn parse(text: &str) -> RemoteApps {
        let mut apps: Vec<(String, Option<Duration>)> = BUILT_IN.iter().map(|id| (id.to_string(), None)).collect();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let mut words = line.split_whitespace();
            let Some(id) = words.next() else { continue };
            let wait = words.next().and_then(|ms| ms.parse::<u64>().ok()).map(|ms| Duration::from_millis(ms.min(5000)));
            let id = id.to_lowercase();
            apps.retain(|(have, _)| *have != id);
            apps.push((id, wait));
        }
        RemoteApps { apps }
    }

    /// The remote apps for the data folder `data_dir`. A missing file leaves the built-in ones.
    pub fn load(data_dir: &Path) -> RemoteApps {
        RemoteApps::parse(&std::fs::read_to_string(data_dir.join(FILE)).unwrap_or_default())
    }

    /// How to paste into the app with bundle id `app_id`.
    pub fn paste_for(&self, app_id: Option<&str>) -> Paste {
        let Some(id) = app_id.map(str::to_lowercase) else { return Paste::LOCAL };
        match self.apps.iter().find(|(have, _)| *have == id) {
            Some((_, wait)) => Paste { wait: wait.unwrap_or(REMOTE_WAIT), ..Paste::REMOTE },
            None => Paste::LOCAL,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_app_is_remote_without_a_file() {
        let apps = RemoteApps::parse("");
        assert_eq!(apps.paste_for(Some("com.microsoft.rdc.macos")), Paste::REMOTE);
        assert_eq!(apps.paste_for(Some("COM.Microsoft.RDC.macos")), Paste::REMOTE);
    }

    #[test]
    fn every_other_app_keeps_the_local_paste() {
        let apps = RemoteApps::parse("");
        for id in ["com.apple.TextEdit", "com.google.Chrome", "com.microsoft.rdc.macos.helper", ""] {
            assert_eq!(apps.paste_for(Some(id)), Paste::LOCAL, "{id}");
        }
        assert_eq!(apps.paste_for(None), Paste::LOCAL);
    }

    #[test]
    fn the_file_adds_apps_with_their_own_wait() {
        let apps = RemoteApps::parse("# remote desktops\n\ntv.parsec.www\n  com.realvnc.vncviewer 600  # slow link\ncom.example.bad abc\n");
        assert_eq!(apps.paste_for(Some("tv.parsec.www")), Paste::REMOTE);
        assert_eq!(apps.paste_for(Some("com.realvnc.vncviewer")).wait, Duration::from_millis(600));
        assert!(apps.paste_for(Some("com.realvnc.vncviewer")).remote);
        // A wait that is not a number falls back to the default.
        assert_eq!(apps.paste_for(Some("com.example.bad")), Paste::REMOTE);
        assert_eq!(apps.paste_for(Some("com.microsoft.rdc.macos")), Paste::REMOTE);
    }

    #[test]
    fn the_file_can_change_a_built_in_wait_and_caps_it() {
        let apps = RemoteApps::parse("com.microsoft.rdc.macos 900\nslow.app 60000");
        assert_eq!(apps.paste_for(Some("com.microsoft.rdc.macos")).wait, Duration::from_millis(900));
        assert_eq!(apps.paste_for(Some("slow.app")).wait, Duration::from_secs(5));
    }

    /// The Mac's clipboard with Windows App in front, as macOS's log showed it on 2026-12-22: it
    /// announces the clipboard only on gaining the keyboard, and the far side fetches the text
    /// at its first paste after that and pastes the same copy until the next announcement.
    #[derive(Default)]
    struct FakeRemote {
        dictation: String,
        clipboard: String,
        count: isize,
        /// The far side's copy. None once a clipboard is announced and not yet fetched.
        far_copy: Option<String>,
        /// Copied in the remote session: reaches the Mac when the window loses the keyboard.
        copied_remotely: Option<String>,
        /// Lands on the Mac's clipboard during the next long wait.
        late_copy: Option<String>,
        cannot_borrow: bool,
        far_field: Vec<String>,
        waited: Duration,
        /// When the window got the keyboard back, on the `waited` clock.
        returned: Duration,
    }

    impl FakeRemote {
        fn put(&mut self, text: &str) {
            self.clipboard = text.into();
            self.count += 1;
        }

        fn dictate(&mut self, text: &str) -> Sent {
            self.dictation = text.into();
            paste(self, Duration::from_millis(2000))
        }
    }

    impl Desk for FakeRemote {
        fn borrow_keyboard(&mut self) -> bool {
            if self.cannot_borrow {
                return false;
            }
            if let Some(text) = self.copied_remotely.take() {
                self.put(&text);
            }
            true
        }
        fn return_keyboard(&mut self) {
            self.far_copy = None;
            self.returned = self.waited;
        }
        fn write(&mut self) -> isize {
            let text = self.dictation.clone();
            self.put(&text);
            self.count
        }
        fn change_count(&self) -> isize {
            self.count
        }
        fn press_paste(&mut self) {
            let text = self.far_copy.get_or_insert(self.clipboard.clone()).clone();
            self.far_field.push(text);
        }
        fn sleep(&mut self, time: Duration) {
            self.waited += time;
            if time > KEYBOARD_SETTLE {
                if let Some(text) = self.late_copy.take() {
                    self.put(&text);
                }
            }
        }
    }

    #[test]
    fn each_dictation_in_a_row_reaches_the_remote_desktop() {
        let mut far = FakeRemote::default();
        for text in ["Good morning.", "Water the plants.", "Is the kettle on?"] {
            assert!(far.dictate(text).announced);
            far.put("what John had copied");
        }
        assert_eq!(far.far_field, ["Good morning.", "Water the plants.", "Is the kettle on?"]);
    }

    #[test]
    fn the_paste_key_waits_for_the_keyboard_even_with_no_wait_of_its_own() {
        let mut far = FakeRemote { dictation: "Good morning.".into(), ..Default::default() };
        paste(&mut far, Duration::ZERO);
        assert_eq!(far.waited - far.returned, KEYBOARD_SETTLE);
    }

    #[test]
    fn without_the_keyboard_it_still_pastes_and_says_nothing_was_announced() {
        let mut far = FakeRemote { cannot_borrow: true, ..Default::default() };
        assert!(!far.dictate("Good morning.").announced);
        // The bug itself: no announcement, so the far side pastes the copy it has.
        far.dictate("Water the plants.");
        assert_eq!(far.far_field, ["Good morning.", "Good morning."]);
    }

    #[test]
    fn a_copy_made_in_the_remote_session_does_not_replace_the_dictation() {
        let mut far = FakeRemote { copied_remotely: Some("copied over there".into()), ..Default::default() };
        far.dictate("Good morning.");
        assert_eq!(far.far_field, ["Good morning."]);
    }

    #[test]
    fn a_copy_landing_during_the_wait_gets_one_more_write() {
        let mut far = FakeRemote { late_copy: Some("copied over there".into()), ..Default::default() };
        let sent = far.dictate("Good morning.");
        assert_eq!(far.far_field, ["Good morning."]);
        assert_eq!(sent.ours, far.count);
        assert_eq!(far.waited, (Duration::from_millis(2000) + KEYBOARD_SETTLE * 2) * 2);
    }

    #[test]
    fn load_reads_the_data_folder() {
        let dir = std::env::temp_dir().join(format!("linflow-remote-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(RemoteApps::load(&dir), RemoteApps::parse(""));
        std::fs::write(dir.join(FILE), "tv.parsec.www\n").unwrap();
        assert!(RemoteApps::load(&dir).paste_for(Some("tv.parsec.www")).remote);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
