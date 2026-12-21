//! Lin Flow Next: the service with its windows. The dashboard, the pill and the toasts are web
//! pages in TypeScript; everything they show comes from `linflow-service` as events, and
//! everything they do is a command below. The menu bar (tray) icon is the app's home.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod panel;

use linflow_core::history::HistoryEntry;
use linflow_core::notes::MeetingNote;
use linflow_core::settings::Settings;
use linflow_service::{DictationState, Event, NoteEvent, Service, ToastAction};
use serde::Serialize;
use std::sync::{Arc, Mutex};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, RunEvent, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

const PILL_HEIGHT: f64 = 40.0;
const PILL_BOTTOM_MARGIN: f64 = 110.0;
const TOAST_WIDTH: f64 = 360.0;

struct Tray {
    // Only Windows swaps the icon; the Mac's stays as `build_tray` set it.
    #[cfg_attr(not(windows), allow(dead_code))]
    icon: TrayIcon,
    status: MenuItem<tauri::Wry>,
    note: MenuItem<tauri::Wry>,
    tracker: MenuItem<tauri::Wry>,
    pill: CheckMenuItem<tauri::Wry>,
}

struct App {
    svc: Arc<Service>,
    tray: Mutex<Option<Tray>>,
    /// The pill's size as its page last measured it.
    pill_width: Mutex<f64>,
}

type Cmd<T> = Result<T, String>;

/// The name in the menu bar and on the window: the data folder's, so a cut-over build is "Lin
/// Flow" and one beside the installed app is "Lin Flow Next".
const NAME: &str = linflow_core::paths::APP_FOLDER;

/// A section of the main window to show: "dictation", "dictionary", "notes", "settings", or
/// "note:<id>".
#[derive(Clone, Serialize)]
struct Navigate {
    to: String,
}

fn main() {
    linflow_service::logging::start(cfg!(debug_assertions));
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app, None)))
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, None))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let handle = app.handle().clone();
            let sink_handle = handle.clone();
            let svc = Service::start(Arc::new(move |e: Event| on_event(&sink_handle, e)));
            let settings = svc.ctx.settings();
            app.manage(App { svc: svc.clone(), tray: Mutex::new(None), pill_width: Mutex::new(220.0) });
            apply_dock(&handle, settings.show_in_dock);
            build_main(&handle, settings.open_window_at_launch)?;
            build_pill(&handle)?;
            build_toast(&handle)?;
            build_tracker(&handle)?;
            build_tray(&handle)?;
            if settings.show_hud {
                show_pill(&handle);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            status,
            press,
            release,
            history,
            stats,
            delete_entry,
            edit_entry,
            retry_entry,
            recording_path,
            copy_text,
            dictionary,
            add_term,
            remove_term,
            add_rule,
            remove_rule,
            edit_rule,
            accept_rule,
            dismiss_rule,
            settings_view,
            skin,
            set_settings,
            set_hotkey,
            set_second_hotkey,
            record_hotkey,
            cancel_record_hotkey,
            request_access,
            notes,
            calendar_day,
            note,
            create_note,
            start_note,
            start_calendar_note,
            stop_note,
            rename_note,
            relabel_speaker,
            save_my_notes,
            delete_notes,
            summarize,
            recap,
            ask,
            transcribe_again,
            copy_markdown,
            save_markdown,
            reveal_note,
            save_audio,
            open_data_folder,
            open_log,
            check_update,
            install_update,
            toast_action,
            toast_layout,
            toast_hide,
            pill_layout,
            pill_moved,
            hide_pill,
            tracker,
            toggle_tracker,
            tracker_hide,
            tracker_open_note,
            pill_menu,
            quit,
        ])
        .build(tauri::generate_context!())
        .expect("Lin Flow could not start");
    app.run(|app, event| match event {
        // Closing the window hides it; only Quit quits.
        RunEvent::ExitRequested { api, code: None, .. } => api.prevent_exit(),
        RunEvent::Exit => shutdown(app),
        // Clicking the app in the Dock or Finder after closing its window brings the window back
        // (John, 2026-11-02: it never came back without a quit and relaunch).
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show_main(app, None),
        _ => {}
    });
}

/// Frees the model and closes an open meeting, then leaves with `_exit`: a normal exit with a
/// model loaded aborts in ggml's Metal teardown and macOS files a crash report.
fn shutdown(app: &AppHandle) -> ! {
    if let Some(state) = app.try_state::<App>() {
        state.svc.shutdown();
    }
    log::logger().flush();
    unsafe { libc::_exit(0) }
}

fn svc(app: &AppHandle) -> Arc<Service> {
    app.state::<App>().svc.clone()
}

// MARK: events

/// Every service event goes to every page; a few also move windows or the tray.
fn on_event(app: &AppHandle, event: Event) {
    let _ = app.emit("linflow", &event);
    match &event {
        Event::State { label, phase } => {
            let app2 = app.clone();
            let (label, phase) = (label.clone(), phase.clone());
            let _ = app.run_on_main_thread(move || update_tray(&app2, Some((&label, &phase))));
        }
        Event::Toast { .. } => {
            let app2 = app.clone();
            let _ = app.run_on_main_thread(move || {
                if let Some(w) = app2.get_webview_window("toast") {
                    panel::show(&w);
                }
            });
        }
        Event::Note { event: NoteEvent::Recording { recording: true, .. } } if svc(app).ctx.settings().call_tracker => {
            let app2 = app.clone();
            let _ = app.run_on_main_thread(move || {
                set_tracker_visible(&app2, true);
                update_tray(&app2, None);
            });
        }
        Event::Note { event: NoteEvent::Recording { id, recording: false } } => {
            let app2 = app.clone();
            let _ = app.run_on_main_thread(move || update_tray(&app2, None));
            close_chat_after_call(app, id);
        }
        Event::Note { event: NoteEvent::Recording { .. } } | Event::SettingsChanged => {
            let app2 = app.clone();
            let _ = app.run_on_main_thread(move || update_tray(&app2, None));
        }
        _ => {}
    }
}

fn navigate(app: &AppHandle, to: &str) {
    show_main(app, Some(to));
}

fn show_main(app: &AppHandle, to: Option<&str>) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
        if let Some(to) = to {
            let _ = w.emit("navigate", Navigate { to: to.into() });
        }
    }
}

// MARK: windows

fn build_main(app: &AppHandle, visible: bool) -> tauri::Result<()> {
    let w = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title(NAME)
        .inner_size(1100.0, 720.0)
        .min_inner_size(900.0, 560.0)
        .visible(visible)
        .build()?;
    set_taskbar_icon(&w);
    let w2 = w.clone();
    w.on_window_event(move |e| {
        if let WindowEvent::CloseRequested { api, .. } = e {
            api.prevent_close();
            let _ = w2.hide();
        }
    });
    Ok(())
}

/// Tauri gives a window only its small icon (tao's `set_window_icon` is ICON_SMALL), and the
/// Windows taskbar shows the big one, so the main window sat on the taskbar as a blank page
/// (MBC262, 2026-11-02). This hands it the exe's own icon as the big one.
#[cfg(windows)]
fn set_taskbar_icon(w: &WebviewWindow) {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, LoadImageW, SendMessageW, ICON_BIG, IMAGE_ICON, LR_SHARED, SM_CXICON, SM_CYICON, WM_SETICON,
    };
    let Ok(h) = w.hwnd() else { return };
    unsafe {
        let Ok(module) = GetModuleHandleW(PCWSTR::null()) else { return };
        // The id tauri-build gives the app icon in the exe's resources (MAKEINTRESOURCE).
        let id = PCWSTR(tauri::utils::platform::WINDOWS_APP_ICON_RESOURCE_ID as usize as *const u16);
        let (cx, cy) = (GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CYICON));
        let Ok(icon) = LoadImageW(Some(HINSTANCE(module.0)), id, IMAGE_ICON, cx, cy, LR_SHARED) else { return };
        let _ = SendMessageW(HWND(h.0 as _), WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(icon.0 as isize)));
    }
}

#[cfg(not(windows))]
fn set_taskbar_icon(_w: &WebviewWindow) {}

fn floating(app: &AppHandle, label: &str, page: &str, width: f64, height: f64, typing: bool) -> tauri::Result<WebviewWindow> {
    let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App(page.into()))
        .title(label)
        .inner_size(width, height)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false)
        .visible(false)
        .visible_on_all_workspaces(true);
    #[cfg(target_os = "macos")]
    let builder = builder.accept_first_mouse(true);
    let w = builder.build()?;
    panel::make_floating(&w, typing);
    Ok(w)
}

fn build_pill(app: &AppHandle) -> tauri::Result<()> {
    let w = floating(app, "pill", "pill.html", 220.0, PILL_HEIGHT, false)?;
    place_pill(app, &w, 220.0);
    Ok(())
}

fn build_toast(app: &AppHandle) -> tauri::Result<()> {
    floating(app, "toast", "toast.html", TOAST_WIDTH, 80.0, false)?;
    Ok(())
}

const TRACKER_WIDTH: f64 = 320.0;
const TRACKER_HEIGHT: f64 = 460.0;

/// The call tracker, at the right edge of the screen near the top, where a call's own window
/// rarely puts anything. Content protection asks to leave it out of screen shares: the Mac's
/// sharingType none, Windows' display affinity. Newer Mac capture (ScreenCaptureKit, which Zoom
/// and Teams use) may not honor it, so hide the panel or share one window when it matters.
fn build_tracker(app: &AppHandle) -> tauri::Result<()> {
    let w = floating(app, "tracker", "tracker.html", TRACKER_WIDTH, TRACKER_HEIGHT, true)?;
    let _ = w.set_content_protected(true);
    keep_tracker_on_screen(app, &w);
    Ok(())
}

/// A window's frame or a screen's usable area, in logical points: x, y, width, height.
type Rect = (f64, f64, f64, f64);

/// Where the tracker goes so all of it is on a screen John has now. It is placed once at launch,
/// and a launch at login against one display arrangement left it above the top of another on
/// 2026-12-09, frameless, so John could neither move nor close it. Kept where it is when it fits
/// on the screen its top edge is on; moved inside that screen when partly off it; put back at
/// its spot on the main screen (right edge, near the top) when its top edge is on no screen.
/// Never taller than the screen, so the heading and the close button stay reachable.
fn tracker_frame(window: Rect, screens: &[Rect], main: Rect) -> Rect {
    const MARGIN: f64 = 16.0;
    let (x, y, w, h) = window;
    // The screen its top edge is on: the edge crosses the screen and sits inside its height.
    let inside = |s: &&Rect| x < s.0 + s.2 && s.0 < x + w && y >= s.1 && y < s.1 + s.3;
    let (screen, (x, y)) = match screens.iter().find(inside) {
        Some(s) => (*s, (x, y)),
        None => (main, (main.0 + main.2 - w - MARGIN, main.1 + 48.0)),
    };
    let (sx, sy, sw, sh) = screen;
    let w = w.min(sw - 2.0 * MARGIN).max(1.0);
    let h = h.min(sh - 2.0 * MARGIN).max(1.0);
    let x = x.clamp(sx, (sx + sw - w).max(sx));
    let y = y.clamp(sy, (sy + sh - h).max(sy));
    (x, y, w, h)
}

/// Moves the tracker onto a screen when it is not wholly on one (`tracker_frame`).
fn keep_tracker_on_screen(app: &AppHandle, w: &WebviewWindow) {
    let monitors = app.available_monitors().unwrap_or_default();
    let area = |m: &tauri::Monitor| {
        let (a, k) = (m.work_area(), m.scale_factor());
        (a.position.x as f64 / k, a.position.y as f64 / k, a.size.width as f64 / k, a.size.height as f64 / k)
    };
    let screens: Vec<Rect> = monitors.iter().map(area).collect();
    let main = screen(app);
    let k = w.scale_factor().unwrap_or(1.0);
    let (Ok(pos), Ok(size)) = (w.outer_position(), w.outer_size()) else { return };
    let now = (pos.x as f64 / k, pos.y as f64 / k, size.width as f64 / k, size.height as f64 / k);
    let fit = tracker_frame(now, &screens, main);
    if fit != now {
        log::info!("tracker: moved onto the screen ({:.0},{:.0} {:.0}x{:.0} -> {:.0},{:.0} {:.0}x{:.0})", now.0, now.1, now.2, now.3, fit.0, fit.1, fit.2, fit.3);
        let _ = w.set_size(LogicalSize::new(fit.2, fit.3));
        let _ = w.set_position(LogicalPosition::new(fit.0, fit.1));
    }
}

/// How long the call chat stays up after its call ends, or after the last answer lands, so a
/// question asked in the last seconds can still be read. The chat is kept in the note's Chat tab.
const CHAT_LINGER_SECONDS: f64 = 10.0;
/// The longest the chat stays up after a call, whatever is still being answered.
const CHAT_LINGER_MAXIMUM_SECONDS: f64 = 300.0;

#[derive(Debug, PartialEq)]
enum ChatAfterCall {
    /// A recording is on again: the chat belongs to it now.
    Leave,
    Wait,
    Close,
}

/// What the call chat does once its call has ended: it closes by itself (John, 2026-12-15: a
/// panel saying "Call ended" should not sit on the screen), after any answer still being written
/// has landed and been up for a moment. `quiet` is the seconds since the call ended or the last
/// answer was still being written, `since_end` the seconds since the call ended.
fn chat_after_call(recording: bool, asking: bool, quiet: f64, since_end: f64) -> ChatAfterCall {
    if recording {
        ChatAfterCall::Leave
    } else if since_end >= CHAT_LINGER_MAXIMUM_SECONDS || (!asking && quiet >= CHAT_LINGER_SECONDS) {
        ChatAfterCall::Close
    } else {
        ChatAfterCall::Wait
    }
}

fn close_chat_after_call(app: &AppHandle, id: &str) {
    let (app, id) = (app.clone(), id.to_string());
    let _ = std::thread::Builder::new().name("linflow.chat-close".into()).spawn(move || {
        let ended = std::time::Instant::now();
        let mut quiet_since = ended;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let s = svc(&app);
            let asking = s.work.is_asking(&id);
            if asking {
                quiet_since = std::time::Instant::now();
            }
            match chat_after_call(s.meetings.recording_id().is_some(), asking, quiet_since.elapsed().as_secs_f64(), ended.elapsed().as_secs_f64()) {
                ChatAfterCall::Leave => return,
                ChatAfterCall::Wait => {}
                ChatAfterCall::Close => {
                    let app2 = app.clone();
                    let _ = app.run_on_main_thread(move || {
                        // Checked again on the main thread: a recording may have just begun.
                        if svc(&app2).meetings.recording_id().is_none() {
                            set_tracker_visible(&app2, false);
                            log::info!("tracker: closed after the call ended");
                        }
                    });
                    return;
                }
            }
        }
    });
}

fn set_tracker_visible(app: &AppHandle, visible: bool) {
    if let Some(w) = app.get_webview_window("tracker") {
        if visible {
            keep_tracker_on_screen(app, &w);
            panel::show(&w);
        } else {
            panel::hide(&w);
        }
    }
}

/// The primary screen in logical points: its size, and where its usable area starts.
fn screen(app: &AppHandle) -> (f64, f64, f64, f64) {
    let m = app.primary_monitor().ok().flatten();
    match m {
        Some(m) => {
            let scale = m.scale_factor();
            let area = m.work_area();
            (area.position.x as f64 / scale, area.position.y as f64 / scale, area.size.width as f64 / scale, area.size.height as f64 / scale)
        }
        None => (0.0, 0.0, 1440.0, 900.0),
    }
}

/// The primary screen whole, menu bar and Dock included, in logical points.
fn whole_screen(app: &AppHandle) -> (f64, f64, f64, f64) {
    match app.primary_monitor().ok().flatten() {
        Some(m) => {
            let scale = m.scale_factor();
            (m.position().x as f64 / scale, m.position().y as f64 / scale, m.size().width as f64 / scale, m.size().height as f64 / scale)
        }
        None => (0.0, 0.0, 1440.0, 900.0),
    }
}

/// The saved spot when there is one, otherwise bottom center. Saved in the Mac app's own
/// convention on the Mac (the pill's bottom edge, up from the bottom of the main screen), so the
/// setting carries over at cutover; top left elsewhere. The whole screen counts, menu bar
/// included: John keeps the pill level with the menu bar, and clamping to the usable area pushed
/// it down under it (2026-11-02).
fn place_pill(app: &AppHandle, w: &WebviewWindow, width: f64) {
    let s = svc(app).ctx.settings();
    let (x0, y0, sw, sh) = screen(app);
    let (fx, fy, fw, fh) = whole_screen(app);
    let (x, y) = match (s.hud_x, s.hud_y) {
        (Some(x), Some(y)) if cfg!(target_os = "macos") => (x, from_bottom(fy, fh, y)),
        (Some(x), Some(y)) => (x, y),
        _ => (x0 + (sw - width) / 2.0, y0 + sh - PILL_BOTTOM_MARGIN - PILL_HEIGHT),
    };
    // Windows keeps it off the taskbar, as before.
    let (cx, cy, cw, ch) = if cfg!(target_os = "macos") { (fx, fy, fw, fh) } else { (x0, y0, sw, sh) };
    let x = x.clamp(cx - width + 40.0, cx + cw - 40.0);
    let y = y.clamp(cy, cy + ch - PILL_HEIGHT);
    let _ = w.set_position(LogicalPosition::new(x, y));
}

/// The Mac's saved height (bottom edge up from the screen's bottom) to a top edge down from its
/// top, and back: the same sum either way.
fn from_bottom(top: f64, height: f64, v: f64) -> f64 {
    top + height - v - PILL_HEIGHT
}

fn show_pill(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("pill") {
        panel::show(&w);
    }
}

fn apply_dock(app: &AppHandle, show: bool) {
    #[cfg(target_os = "macos")]
    {
        let _ = app.set_activation_policy(if show { tauri::ActivationPolicy::Regular } else { tauri::ActivationPolicy::Accessory });
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, show);
}

// MARK: tray

// The Mac's menu bar takes a black template glyph and tints it, and it never changes. It is Lin
// WUD's JL mark, rendered at 64 px from `Icon.draw` in lin-wud's `mac/Sources/LinWUD/Icon.swift`,
// which lin-wud#194 deleted (read it with `git show 459dfda^:mac/Sources/LinWUD/Icon.swift` there
// to redraw it). Lin WUD and Zap gave up their own menu bar items, so this is the one icon
// for all three (John, 2026-11-10). It is not a mic and has no recording look, because macOS
// already draws its own orange mic while one is open, and no app can hide that. Windows has no
// such indicator and shows a tray icon as it is, so there it is the Lin Flow mark, with a red dot
// while recording, as the C# app had.
#[cfg(windows)]
const TRAY_IDLE: &[u8] = include_bytes!("../icons/windows/tray.png");
#[cfg(windows)]
const TRAY_BUSY: &[u8] = include_bytes!("../icons/windows/tray-recording.png");
#[cfg(not(windows))]
const TRAY_IDLE: &[u8] = include_bytes!("../icons/tray@2x.png");

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let state = app.state::<App>();
    let status = MenuItem::with_id(app, "status", NAME, false, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", format!("Open {NAME}"), true, None::<&str>)?;
    let note = MenuItem::with_id(app, "note", "Start Meeting Note", true, None::<&str>)?;
    let tracker = MenuItem::with_id(app, "tracker", "Show Call Chat", false, None::<&str>)?;
    let pill = CheckMenuItem::with_id(app, "pill", "Show Pill", true, state.svc.ctx.settings().show_hud, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", format!("Quit {NAME}"), true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&status, &PredefinedMenuItem::separator(app)?, &open, &note, &tracker, &pill, &PredefinedMenuItem::separator(app)?, &quit])?;
    let icon = tauri::image::Image::from_bytes(TRAY_IDLE)?;
    let tray = TrayIconBuilder::with_id("main")
        .icon(icon)
        .icon_as_template(true)
        .tooltip(NAME)
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, e| match e.id().as_ref() {
            "open" => show_main(app, None),
            "note" => {
                let s = svc(app);
                if s.meetings.recording_id().is_some() {
                    s.stop_note();
                } else {
                    match s.start_note(None, None) {
                        Ok(id) => navigate(app, &format!("note:{id}")),
                        Err(e) => s.ctx.toast(linflow_service::Toast::new("Could not start the note", e).warning()),
                    }
                }
            }
            "tracker" => set_tracker_visible(app, true),
            "pill" => {
                let show = !svc(app).ctx.settings().show_hud;
                set_pill_visible(app, show);
            }
            "quit" => shutdown(app),
            _ => {}
        })
        .build(app)?;
    *state.tray.lock().unwrap() = Some(Tray { icon: tray, status, note, tracker, pill });
    update_tray(app, None);
    Ok(())
}

fn update_tray(app: &AppHandle, state: Option<(&str, &str)>) {
    // The service starts, and sends its first states, before setup manages `App`, and on the
    // Mac those calls run at once on the main thread. `state()` would panic there, inside
    // did_finish_launching, which cannot unwind: the app aborted 0.3 s after every launch.
    // There is no tray yet either; `build_tray` brings it up to date.
    let Some(app_state) = app.try_state::<App>() else { return };
    let s = app_state.svc.clone();
    let st = s.status();
    let (label, phase) = state.map(|(l, p)| (l.to_string(), p.to_string())).unwrap_or((st.label.clone(), st.phase.clone()));
    let guard = app_state.tray.lock().unwrap();
    let Some(t) = guard.as_ref() else { return };
    let line = if phase == "idle" { format!("Hold {} to talk", st.hotkey_label) } else { label };
    let _ = t.status.set_text(line);
    let recording = s.meetings.recording_id().is_some();
    let (note, tracker) = meeting_menu(recording);
    let _ = t.note.set_text(note);
    let _ = t.tracker.set_enabled(tracker);
    let _ = t.pill.set_checked(s.ctx.settings().show_hud);
    #[cfg(windows)]
    {
        let busy = phase == "recording" || recording;
        if let Ok(img) = tauri::image::Image::from_bytes(if busy { TRAY_BUSY } else { TRAY_IDLE }) {
            let _ = t.icon.set_icon(Some(img));
        }
    }
}

/// The menu bar's meeting items: Start or Stop, and whether "Show Call Chat" can be chosen.
/// It brings back a tracker closed mid-call; before this the only way was the pill's own menu,
/// and John lost the panel for the rest of the 2026-12-08 11:00 review. A closed tracker also
/// comes back by itself at the next recording (`on_event`).
fn meeting_menu(recording: bool) -> (&'static str, bool) {
    if recording {
        ("Stop Meeting Note", true)
    } else {
        ("Start Meeting Note", false)
    }
}

fn set_pill_visible(app: &AppHandle, show: bool) {
    svc(app).ctx.update_settings(|s| s.show_hud = show);
    if let Some(w) = app.get_webview_window("pill") {
        if show {
            panel::show(&w);
        } else {
            panel::hide(&w);
        }
    }
    update_tray(app, None);
}

// MARK: commands: status and the pill

#[tauri::command]
fn status(app: State<'_, App>) -> linflow_service::StatusView {
    app.svc.status()
}

#[tauri::command]
fn press(app: State<'_, App>) {
    app.svc.dictation.press();
}

#[tauri::command]
fn release(app: State<'_, App>) {
    app.svc.dictation.release();
}

/// The pill page measured itself: fit the window to it.
#[tauri::command]
fn pill_layout(handle: AppHandle, app: State<'_, App>, width: f64) {
    let Some(w) = handle.get_webview_window("pill") else { return };
    let old = std::mem::replace(&mut *app.pill_width.lock().unwrap(), width);
    if (old - width).abs() < 0.5 {
        return;
    }
    // Grow and shrink around the left edge, as the Mac pill does.
    let _ = w.set_size(LogicalSize::new(width, PILL_HEIGHT));
}

/// The pill was dragged: remember where.
#[tauri::command]
fn pill_moved(handle: AppHandle, app: State<'_, App>) {
    let Some(w) = handle.get_webview_window("pill") else { return };
    let Ok(pos) = w.outer_position() else { return };
    let scale = w.scale_factor().unwrap_or(1.0);
    let (x, y) = (pos.x as f64 / scale, pos.y as f64 / scale);
    let (_, fy, _, fh) = whole_screen(&handle);
    let saved_y = if cfg!(target_os = "macos") { from_bottom(fy, fh, y) } else { y };
    app.svc.ctx.update_settings(|s| {
        s.hud_x = Some(x);
        s.hud_y = Some(saved_y);
    });
}

#[tauri::command]
fn tracker(app: State<'_, App>, id: String) -> linflow_core::meeting::tracker::Tracker {
    app.svc.tracker(&id)
}

#[tauri::command]
fn toggle_tracker(app: State<'_, App>, id: String, item: String) -> Cmd<linflow_core::meeting::tracker::Tracker> {
    app.svc.toggle_tracker(&id, &item)
}

#[tauri::command]
fn tracker_hide(handle: AppHandle) {
    set_tracker_visible(&handle, false);
}

#[tauri::command]
fn tracker_open_note(handle: AppHandle, id: String) {
    navigate(&handle, &format!("note:{id}"));
}

#[tauri::command]
fn hide_pill(handle: AppHandle) {
    set_pill_visible(&handle, false);
}

/// The pill's click menu: the main window's sections, and a meeting note.
#[tauri::command]
fn pill_menu(handle: AppHandle, item: String) {
    match item.as_str() {
        "note" => {
            let s = svc(&handle);
            if s.meetings.recording_id().is_some() {
                s.stop_note();
            } else if let Ok(id) = s.start_note(None, None) {
                navigate(&handle, &format!("note:{id}"));
            }
        }
        "tracker" => set_tracker_visible(&handle, true),
        other => navigate(&handle, other),
    }
}

// MARK: commands: toasts

#[tauri::command]
fn toast_action(handle: AppHandle, app: State<'_, App>, action: ToastAction) {
    let svc = app.svc.clone();
    // Off the main thread: starting or stopping a meeting takes a moment.
    std::thread::spawn(move || {
        if let Some(to) = svc.toast_action(action) {
            if let Some(path) = to.strip_prefix("open:") {
                use tauri_plugin_opener::OpenerExt;
                let _ = handle.opener().open_path(path, None::<&str>);
            } else {
                let h = handle.clone();
                let _ = handle.run_on_main_thread(move || navigate(&h, &to));
            }
        }
    });
}

/// The toast page measured its stack: fit the window and put it above the pill.
#[tauri::command]
fn toast_layout(handle: AppHandle, app: State<'_, App>, height: f64) {
    let Some(w) = handle.get_webview_window("toast") else { return };
    let height = height.max(10.0);
    let _ = w.set_size(LogicalSize::new(TOAST_WIDTH, height));
    let (x0, y0, sw, sh) = screen(&handle);
    let pill = handle.get_webview_window("pill").filter(|_| app.svc.ctx.settings().show_hud);
    let (x, y) = match pill.and_then(|p| Some((p.outer_position().ok()?, p.scale_factor().ok()?))) {
        Some((pos, scale)) => {
            let (px, py) = (pos.x as f64 / scale, pos.y as f64 / scale);
            let width = *app.pill_width.lock().unwrap();
            let x = px + width / 2.0 - TOAST_WIDTH / 2.0;
            // Above the pill when there is room, below it when there is not.
            let y = if py - 8.0 - height >= y0 { py - 8.0 - height } else { py + PILL_HEIGHT + 8.0 };
            (x, y)
        }
        None => (x0 + (sw - TOAST_WIDTH) / 2.0, y0 + sh - 150.0 - height),
    };
    let x = x.clamp(x0 + 8.0, (x0 + sw - TOAST_WIDTH - 8.0).max(x0 + 8.0));
    let y = y.clamp(y0 + 8.0, (y0 + sh - height - 8.0).max(y0 + 8.0));
    let _ = w.set_position(LogicalPosition::new(x, y));
    panel::show(&w);
}

#[tauri::command]
fn toast_hide(handle: AppHandle) {
    if let Some(w) = handle.get_webview_window("toast") {
        panel::hide(&w);
    }
}

// MARK: commands: dictations

#[tauri::command]
fn history(app: State<'_, App>) -> Vec<HistoryEntry> {
    app.svc.history()
}

#[tauri::command]
fn stats(app: State<'_, App>) -> linflow_service::StatsView {
    app.svc.stats()
}

#[tauri::command]
fn delete_entry(app: State<'_, App>, id: String) -> Cmd<()> {
    app.svc.delete_entry(&id)
}

#[tauri::command]
async fn edit_entry(app: State<'_, App>, id: String, text: String) -> Cmd<()> {
    app.svc.edit_entry(&id, &text)
}

#[tauri::command]
async fn retry_entry(app: State<'_, App>, id: String) -> Cmd<HistoryEntry> {
    app.svc.retry_entry(&id)
}

#[tauri::command]
fn recording_path(app: State<'_, App>, id: String) -> Option<String> {
    app.svc.audio_path(&id)
}

#[tauri::command]
fn copy_text(text: String) {
    linflow_platform::copy(&text);
}

// MARK: commands: dictionary

#[tauri::command]
fn dictionary(app: State<'_, App>) -> linflow_service::DictionaryView {
    app.svc.dictionary()
}

#[tauri::command]
fn add_term(app: State<'_, App>, term: String) -> Cmd<()> {
    app.svc.ctx.dictionary.add_term(&term).map_err(|e| e.to_string())
}

#[tauri::command]
fn remove_term(app: State<'_, App>, term: String) -> Cmd<()> {
    app.svc.ctx.dictionary.remove_term(&term).map_err(|e| e.to_string())
}

#[tauri::command]
fn add_rule(app: State<'_, App>, from: String, to: String) -> Cmd<()> {
    app.svc.ctx.dictionary.add_rule(&from, &to).map_err(|e| e.to_string())
}

#[tauri::command]
fn remove_rule(app: State<'_, App>, from: String) -> Cmd<()> {
    app.svc.ctx.dictionary.remove_rule(&from).map_err(|e| e.to_string())
}

#[tauri::command]
fn edit_rule(app: State<'_, App>, original: String, from: String, to: String) -> Cmd<()> {
    app.svc.ctx.dictionary.edit_rule(&original, &from, &to).map_err(|e| e.to_string())
}

/// `original` comes with a suggestion fixed in the window first: its left side as it was offered.
#[tauri::command]
fn accept_rule(app: State<'_, App>, from: String, to: String, original: Option<String>) -> Cmd<()> {
    let d = &app.svc.ctx.dictionary;
    match original {
        Some(original) => d.accept_edited(&original, &from, &to),
        None => d.accept(&from, &to),
    }
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn dismiss_rule(app: State<'_, App>, from: String) -> Cmd<()> {
    app.svc.ctx.dictionary.dismiss(&from).map_err(|e| e.to_string())
}

// MARK: commands: settings

#[tauri::command]
fn settings_view(app: State<'_, App>) -> linflow_service::SettingsView {
    app.svc.settings_view()
}

/// Just the skin, for the pill, the toasts and the call panel, which ask again on every
/// settings change (a pill drag is one) and need nothing else from `settings_view`.
#[tauri::command]
fn skin(app: State<'_, App>) -> String {
    app.svc.ctx.settings().skin
}

#[tauri::command]
fn set_settings(handle: AppHandle, app: State<'_, App>, settings: Settings) {
    let old = app.svc.ctx.settings();
    app.svc.set_settings(settings.clone());
    if old.show_in_dock != settings.show_in_dock {
        apply_dock(&handle, settings.show_in_dock);
    }
    if old.show_hud != settings.show_hud {
        set_pill_visible(&handle, settings.show_hud);
    }
    if old.launch_at_login != settings.launch_at_login {
        use tauri_plugin_autostart::ManagerExt;
        let launcher = handle.autolaunch();
        let result = if settings.launch_at_login { launcher.enable() } else { launcher.disable() };
        if let Err(e) = result {
            log::warn!("launch at login: {e}");
        }
    }
}

#[tauri::command]
fn set_hotkey(app: State<'_, App>, raw: String) -> Cmd<()> {
    app.svc.set_hotkey(&raw)
}

#[tauri::command]
fn set_second_hotkey(app: State<'_, App>, raw: String) -> Cmd<()> {
    app.svc.set_second_hotkey(&raw)
}

#[tauri::command]
fn record_hotkey(app: State<'_, App>, second: Option<bool>) {
    app.svc.record_hotkey(second.unwrap_or(false));
}

#[tauri::command]
fn cancel_record_hotkey(app: State<'_, App>) {
    app.svc.cancel_record_hotkey();
}

#[tauri::command]
fn request_access(app: State<'_, App>) -> bool {
    app.svc.request_access()
}

#[tauri::command]
fn open_data_folder(handle: AppHandle, app: State<'_, App>) {
    use tauri_plugin_opener::OpenerExt;
    let _ = handle.opener().open_path(app.svc.ctx.data_dir.display().to_string(), None::<&str>);
}

#[tauri::command]
fn open_log(handle: AppHandle) {
    use tauri_plugin_opener::OpenerExt;
    let _ = handle.opener().open_path(linflow_service::logging::path().display().to_string(), None::<&str>);
}

#[tauri::command]
async fn check_update(app: State<'_, App>) -> Cmd<linflow_service::update::UpdateView> {
    Ok(app.svc.check_update())
}

/// Starts the swap, then quits so PowerShell can replace the files. It opens Lin Flow again.
#[tauri::command]
async fn install_update(handle: AppHandle, app: State<'_, App>) -> Cmd<()> {
    app.svc.install_update()?;
    shutdown(&handle);
}

// MARK: commands: notes

#[tauri::command]
fn notes(app: State<'_, App>) -> Vec<MeetingNote> {
    app.svc.notes()
}

#[tauri::command]
fn note(app: State<'_, App>, id: String) -> Option<linflow_service::NoteDetail> {
    app.svc.note(&id)
}

#[tauri::command]
fn create_note(app: State<'_, App>) -> Cmd<MeetingNote> {
    app.svc.create_note()
}

/// The Calendar section: today's and tomorrow's meetings. Reading the calendar runs `gws`, a
/// second or two, so it runs off the async workers.
#[tauri::command]
async fn calendar_day(app: State<'_, App>, refresh: bool) -> Cmd<linflow_service::CalendarView> {
    let svc = app.svc.clone();
    tauri::async_runtime::spawn_blocking(move || svc.calendar_day(refresh)).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn start_note(app: State<'_, App>, id: Option<String>) -> Cmd<String> {
    app.svc.start_note(id.as_deref(), None)
}

#[tauri::command]
async fn start_calendar_note(app: State<'_, App>, event: String) -> Cmd<String> {
    let svc = app.svc.clone();
    tauri::async_runtime::spawn_blocking(move || svc.start_calendar_note(&event)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn stop_note(app: State<'_, App>) -> Cmd<Option<String>> {
    Ok(app.svc.stop_note())
}

#[tauri::command]
fn rename_note(app: State<'_, App>, id: String, title: String) -> Cmd<MeetingNote> {
    app.svc.rename_note(&id, &title)
}

#[tauri::command]
fn relabel_speaker(app: State<'_, App>, id: String, from: String, to: String) -> Cmd<()> {
    app.svc.relabel_speaker(&id, &from, &to)
}

#[tauri::command]
fn save_my_notes(app: State<'_, App>, id: String, text: String) -> Cmd<()> {
    app.svc.save_my_notes(&id, &text)
}

#[tauri::command]
fn delete_notes(app: State<'_, App>, ids: Vec<String>) -> Cmd<()> {
    app.svc.delete_notes(&ids, &|p: &std::path::Path| trash::delete(p).map_err(std::io::Error::other))
}

#[tauri::command]
fn summarize(app: State<'_, App>, id: String) {
    app.svc.summarize(&id);
}

#[tauri::command]
fn recap(app: State<'_, App>, id: String, minutes: f64) {
    app.svc.recap(&id, minutes);
}

#[tauri::command]
fn ask(app: State<'_, App>, id: String, question: String) {
    app.svc.ask(&id, &question);
}

#[tauri::command]
fn transcribe_again(app: State<'_, App>, id: String) -> Cmd<()> {
    app.svc.transcribe_again(&id)
}

#[tauri::command]
fn copy_markdown(app: State<'_, App>, id: String) -> Cmd<()> {
    let md = app.svc.note_markdown(&id).ok_or("That meeting is gone.")?;
    linflow_platform::copy(&md);
    Ok(())
}

#[tauri::command]
async fn save_markdown(handle: AppHandle, app: State<'_, App>, id: String) -> Cmd<bool> {
    use tauri_plugin_dialog::DialogExt;
    let md = app.svc.note_markdown(&id).ok_or("That meeting is gone.")?;
    let title = app.svc.ctx.notes.load(&id).map(|n| n.title).unwrap_or_else(|| "Meeting".into());
    let Some(path) = handle.dialog().file().set_file_name(format!("{}.md", title.replace('/', "-"))).add_filter("Markdown", &["md"]).blocking_save_file() else {
        return Ok(false);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    std::fs::write(path, md).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Both sides of the meeting as one file, wherever John picks, then shown in the Finder.
#[tauri::command]
async fn save_audio(handle: AppHandle, app: State<'_, App>, id: String) -> Cmd<bool> {
    use linflow_core::audio_export::preferred_format;
    use tauri_plugin_dialog::DialogExt;
    use tauri_plugin_opener::OpenerExt;
    app.svc.can_save_audio(&id)?;
    let format = preferred_format();
    let title = app.svc.ctx.notes.load(&id).map(|n| n.title).unwrap_or_else(|| "Meeting".into());
    let name = linflow_core::notes::file_name(&title, format.ext());
    let kind = format.ext().to_uppercase();
    let Some(path) = handle.dialog().file().set_file_name(name).add_filter(kind, &[format.ext()]).blocking_save_file() else {
        return Ok(false);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    let svc = app.svc.clone();
    let to = path.clone();
    tauri::async_runtime::spawn_blocking(move || svc.save_audio(&id, &to, format)).await.map_err(|e| e.to_string())??;
    let _ = handle.opener().reveal_item_in_dir(path);
    Ok(true)
}

#[tauri::command]
fn reveal_note(handle: AppHandle, app: State<'_, App>, id: String) {
    use tauri_plugin_opener::OpenerExt;
    let _ = handle.opener().reveal_item_in_dir(app.svc.ctx.notes.folder(&id));
}

#[tauri::command]
fn quit(handle: AppHandle) {
    shutdown(&handle);
}

#[allow(dead_code)]
fn _state_is_used(_: DictationState) {}

#[cfg(test)]
mod tests {
    use super::*;

    // Made-up screens: a 1512x982 laptop with a 37-point menu bar, and a display above it.
    const LAPTOP: Rect = (0.0, 37.0, 1512.0, 945.0);
    const ABOVE: Rect = (0.0, -1080.0, 1920.0, 1055.0);

    #[test]
    fn the_call_chat_closes_by_itself_after_the_call() {
        use ChatAfterCall::*;
        assert_eq!(chat_after_call(false, false, 2.0, 2.0), Wait, "a moment to see the call ended");
        assert_eq!(chat_after_call(false, false, 10.0, 10.0), Close);
        assert_eq!(chat_after_call(false, true, 0.0, 40.0), Wait, "an answer still being written is waited for");
        assert_eq!(chat_after_call(false, false, 3.0, 43.0), Wait, "and stays up a moment to be read");
        assert_eq!(chat_after_call(false, false, 10.0, 50.0), Close);
        assert_eq!(chat_after_call(false, true, 0.0, 300.0), Close, "never stuck open on an answer that does not end");
        assert_eq!(chat_after_call(true, false, 60.0, 60.0), Leave, "the next call's chat is not closed");
    }

    #[test]
    fn a_tracker_on_screen_stays_where_john_put_it() {
        let w = (1100.0, 100.0, 320.0, 460.0);
        assert_eq!(tracker_frame(w, &[LAPTOP], LAPTOP), w);
        let on_upper = (200.0, -900.0, 320.0, 460.0);
        assert_eq!(tracker_frame(on_upper, &[LAPTOP, ABOVE], LAPTOP), on_upper, "a second display is a place too");
    }

    #[test]
    fn a_tracker_above_the_screen_comes_back_to_its_spot() {
        // Placed on a display that is gone now: its top edge is on no screen.
        let lost = (1500.0, -1000.0, 320.0, 460.0);
        assert_eq!(tracker_frame(lost, &[LAPTOP], LAPTOP), (1512.0 - 320.0 - 16.0, 37.0 + 48.0, 320.0, 460.0));
        // Above the menu bar of the only screen.
        let high = (1100.0, -30.0, 320.0, 460.0);
        let (_, y, _, _) = tracker_frame(high, &[LAPTOP], LAPTOP);
        assert!(y >= 37.0, "{y}");
    }

    #[test]
    fn a_tracker_hanging_off_an_edge_is_pulled_in_and_never_taller_than_the_screen() {
        let off_right = (1400.0, 100.0, 320.0, 460.0);
        assert_eq!(tracker_frame(off_right, &[LAPTOP], LAPTOP), (1512.0 - 320.0, 100.0, 320.0, 460.0));
        let low = (1100.0, 800.0, 320.0, 460.0);
        assert_eq!(tracker_frame(low, &[LAPTOP], LAPTOP), (1100.0, 37.0 + 945.0 - 460.0, 320.0, 460.0));
        let tall = (1100.0, 100.0, 320.0, 1400.0);
        let (_, y, _, h) = tracker_frame(tall, &[LAPTOP], LAPTOP);
        assert_eq!(h, 945.0 - 32.0);
        assert!(y >= 37.0 && y + h <= 37.0 + 945.0, "{y} {h}");
    }

    #[test]
    fn the_call_tracker_can_be_brought_back_from_the_menu_bar_while_recording() {
        assert_eq!(meeting_menu(true), ("Stop Meeting Note", true));
        assert_eq!(meeting_menu(false), ("Start Meeting Note", false));
    }
}
