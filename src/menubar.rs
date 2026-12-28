//! The menu bar fella. Left-click arms for one lid close (or stands down if
//! already armed), and so do holding Option while shutting the lid and
//! ⌃⌥⌘L, which also works with the lid already shut on an external keyboard;
//! right-click opens the menu.
//!
//! The app opts out of App Nap. Without that, macOS throttles an idle
//! windowless app so hard that the Option + close check stops running in time.
//!
//! The session itself runs on a worker thread through `session::start`/`run`, so every safety guarantee of
//! the CLI holds here too.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::{gesture, power};
use crate::session::{self, ArmOptions, Reason, Stop};

const LOGIN_AGENT_LABEL: &str = "com.martingbeck.lidawake";

/// Raw RGBA template icons made by `scripts/make_icons.py`, all this size.
const ICON_WIDTH: u32 = 64;
const ICON_HEIGHT: u32 = 64;
const ICON_ASLEEP: &[u8] = include_bytes!("../assets/icon-asleep.rgba");
const ICON_ARMED: &[u8] = include_bytes!("../assets/icon-armed-filled.rgba");
const ICON_WORKING: &[u8] = include_bytes!("../assets/icon-working.rgba");

enum UserEvent {
    Tray(TrayIconEvent),
    Menu(MenuEvent),
    OptionClose,
    Hotkey,
    Armed,
    ArmFailed(String),
    Lid,
    Disarmed(Reason),
}

#[derive(Clone, Copy, PartialEq)]
enum Mood {
    Napping,
    ArmedOnce,
    ArmedKeep,
    Working,
}

impl Mood {
    fn icon(self) -> Icon {
        let rgba = match self {
            Mood::Napping => ICON_ASLEEP,
            Mood::ArmedOnce | Mood::ArmedKeep => ICON_ARMED,
            Mood::Working => ICON_WORKING,
        };
        Icon::from_rgba(rgba.to_vec(), ICON_WIDTH, ICON_HEIGHT).expect("embedded icon has the wrong size")
    }

    /// `gesture`: whether Option + close works on this Mac.
    fn line(self, gesture: bool) -> &'static str {
        match self {
            Mood::Napping if !gesture => "Napping. Click my icon before closing the lid to keep me up.",
            Mood::Napping => "Napping. Hold Option while closing the lid to keep me up.",
            Mood::ArmedOnce => "Armed for one close. Shut the lid, I've got it.",
            Mood::ArmedKeep => "Armed until you tell me to stop.",
            Mood::Working => "Lid's shut, Mac's still grinding.",
        }
    }
}

/// A running session on its worker thread.
struct Active {
    /// What the worker should do, as `Stop` encoded by `stop_code`.
    stop: Arc<AtomicU8>,
    thread: JoinHandle<()>,
    /// Shared with the session: false ends it when the lid opens.
    keep: Arc<AtomicBool>,
    /// Confirm arming with a notification, for arming without looking at the menu bar.
    announce: bool,
    /// Stand-down requested; the worker may still be holding lid sleep off
    /// until a docked Mac's lid opens or its cable comes out.
    standing_down: bool,
}

fn stop_code(stop: Stop) -> u8 {
    match stop {
        Stop::No => 0,
        Stop::Graceful => 1,
        Stop::Now => 2,
    }
}

impl Active {
    fn stand_down(&mut self) {
        self.stop.store(stop_code(Stop::Graceful), Ordering::Relaxed);
        self.standing_down = true;
    }

    /// Cancel a pending stand-down; the session never stopped holding.
    fn resume(&mut self) {
        self.stop.store(stop_code(Stop::No), Ordering::Relaxed);
        self.standing_down = false;
    }

    /// Resume with the mode just picked from the menu.
    fn resume_as(&mut self, keep: bool) {
        self.keep.store(keep, Ordering::Relaxed);
        self.resume();
    }

    fn keeps(&self) -> bool {
        self.keep.load(Ordering::Relaxed)
    }

    fn stop_now_and_wait(self) {
        self.stop.store(stop_code(Stop::Now), Ordering::Relaxed);
        let _ = self.thread.join();
    }
}

/// The face for an armed session given where the lid is right now.
fn armed_mood(keep: bool) -> Mood {
    match (power::lid_closed().unwrap_or(false), keep) {
        (true, _) => Mood::Working,
        (false, true) => Mood::ArmedKeep,
        (false, false) => Mood::ArmedOnce,
    }
}

struct Ui {
    tray: TrayIcon,
    status: MenuItem,
    arm_once: MenuItem,
    arm_keep: MenuItem,
    disarm: MenuItem,
    login: CheckMenuItem,
    quit: MenuItem,
    gesture: bool,
}

impl Ui {
    fn build() -> Self {
        let gesture = gesture::supported();
        let status = MenuItem::new(Mood::Napping.line(gesture), false, None);
        let arm_once = MenuItem::new("Stay awake for one lid close", true, None);
        let arm_keep = MenuItem::new("Stay awake until I say stop", true, None);
        let disarm = MenuItem::new("Stand down", false, None);
        let login = CheckMenuItem::new("Open at login", true, login_agent_path().exists(), None);
        let quit = MenuItem::new("Quit lidawake", true, None);
        let menu = Menu::new();
        let _ = menu.append_items(&[
            &status,
            &PredefinedMenuItem::separator(),
            &arm_once,
            &arm_keep,
            &disarm,
            &PredefinedMenuItem::separator(),
            &login,
            &quit,
        ]);
        let tray = TrayIconBuilder::new()
            .with_icon(Mood::Napping.icon())
            .with_icon_as_template(true)
            .with_tooltip(if gesture {
                "lidawake: click or hold Option while closing the lid to arm"
            } else {
                "lidawake: click to arm, then close the lid"
            })
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .expect("could not create the menu bar item");
        Self { tray, status, arm_once, arm_keep, disarm, login, quit, gesture }
    }

    fn show(&self, mood: Mood) {
        // Template icons take the menu bar's own colour in light and dark mode.
        let _ = self.tray.set_icon_with_as_template(Some(mood.icon()), true);
        self.status.set_text(mood.line(self.gesture));
        let armed = mood != Mood::Napping;
        self.arm_once.set_enabled(!armed);
        self.arm_keep.set_enabled(!armed);
        self.disarm.set_enabled(armed);
    }
}

pub fn run() -> Result<(), String> {
    clean_up_leftovers();

    let quit_signal = Arc::new(AtomicBool::new(false));
    for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        signal_hook::flag::register(sig, Arc::clone(&quit_signal)).map_err(|e| e.to_string())?;
    }

    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
    }
    let proxy = event_loop.create_proxy();
    let tray_proxy = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |e| {
        let _ = tray_proxy.send_event(UserEvent::Tray(e));
    }));
    let menu_proxy = proxy.clone();
    MenuEvent::set_event_handler(Some(move |e| {
        let _ = menu_proxy.send_event(UserEvent::Menu(e));
    }));

    // Keep macOS from napping the app; held for the life of the process.
    let no_nap = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
        &NSString::from_str("Watching for Option + lid close"),
    );

    // ⌃⌥⌘L toggles. If another app already owns the shortcut, the rest of
    // lidawake still works.
    let hotkeys = GlobalHotKeyManager::new().map_err(|e| e.to_string())?;
    let toggle = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER), Code::KeyL);
    match hotkeys.register(toggle) {
        Ok(()) => session::log("registered ⌃⌥⌘L"),
        Err(e) => session::log(&format!("could not register ⌃⌥⌘L: {e}")),
    }
    let hotkey_proxy = proxy.clone();
    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
        if e.state == HotKeyState::Pressed {
            let _ = hotkey_proxy.send_event(UserEvent::Hotkey);
        }
    }));

    let gesture_proxy = proxy.clone();
    std::thread::spawn(move || {
        gesture::watch(|| {
            let _ = gesture_proxy.send_event(UserEvent::OptionClose);
        })
    });

    let mut ui: Option<Ui> = None;
    let mut active: Option<Active> = None;

    event_loop.run(move |event, _, control_flow| {
        let _ = (&no_nap, &hotkeys);
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_secs(1));

        if quit_signal.load(Ordering::Relaxed) {
            if let Some(a) = active.take() {
                a.stop_now_and_wait();
            }
            *control_flow = ControlFlow::Exit;
            return;
        }

        match event {
            // The status item has to be created once the loop is running.
            Event::NewEvents(StartCause::Init) => ui = Some(Ui::build()),
            Event::UserEvent(user_event) => {
                let Some(ui) = ui.as_ref() else { return };
                match user_event {
                    UserEvent::Tray(TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }) => match active.as_mut() {
                        Some(a) if !a.standing_down => {
                            a.stand_down();
                            ui.show(Mood::Napping);
                        }
                        Some(a) => {
                            a.resume();
                            ui.show(armed_mood(a.keeps()));
                        }
                        None => active = Some(arm(&proxy, false)),
                    },
                    UserEvent::Tray(_) => {}
                    UserEvent::OptionClose => match active.as_mut() {
                        None => {
                            session::log("Option + lid close");
                            active = Some(arm(&proxy, false));
                        }
                        Some(a) if a.standing_down => {
                            session::log("Option + lid close (resumed)");
                            a.resume();
                            ui.show(armed_mood(a.keeps()));
                        }
                        Some(_) => {}
                    },
                    // Used without looking at the menu bar, often lid shut, so it
                    // answers with a notification.
                    UserEvent::Hotkey => {
                        session::log("⌃⌥⌘L pressed");
                        match active.as_mut() {
                            Some(a) if !a.standing_down => {
                                a.stand_down();
                                ui.show(Mood::Napping);
                                notify("Off duty", "Closing the lid sleeps your Mac like normal again.");
                            }
                            Some(a) => {
                                a.resume();
                                ui.show(armed_mood(a.keeps()));
                                notify("Armed", "Back on. Opening the lid turns me off.");
                            }
                            None => {
                                let mut a = arm(&proxy, false);
                                a.announce = true;
                                active = Some(a);
                            }
                        }
                    }
                    UserEvent::Menu(e) if e.id == *ui.arm_once.id() || e.id == *ui.arm_keep.id() => {
                        let keep = e.id == *ui.arm_keep.id();
                        match active.as_mut() {
                            None => active = Some(arm(&proxy, keep)),
                            Some(a) if a.standing_down => {
                                a.resume_as(keep);
                                ui.show(armed_mood(keep));
                            }
                            Some(_) => {}
                        }
                    }
                    UserEvent::Menu(e) if e.id == *ui.disarm.id() => {
                        if let Some(a) = active.as_mut() {
                            a.stand_down();
                            ui.show(Mood::Napping);
                        }
                    }
                    UserEvent::Menu(e) if e.id == *ui.login.id() => {
                        if let Err(err) = set_open_at_login(ui.login.is_checked()) {
                            ui.login.set_checked(!ui.login.is_checked());
                            notify("Couldn't change the login setting", &err);
                        }
                    }
                    UserEvent::Menu(e) if e.id == *ui.quit.id() => {
                        if let Some(a) = active.take() {
                            a.stop_now_and_wait();
                        }
                        *control_flow = ControlFlow::Exit;
                    }
                    UserEvent::Menu(_) => {}
                    UserEvent::Armed => {
                        let keep = active.as_ref().is_some_and(Active::keeps);
                        // Armed with the lid already shut (docked, via the
                        // shortcut): it is already working.
                        let closed = power::lid_closed().unwrap_or(false);
                        ui.show(armed_mood(keep));
                        if active.as_ref().is_some_and(|a| a.announce) {
                            let body = if closed {
                                "Pull the cable whenever, I'll keep it running. Opening the lid turns me off."
                            } else {
                                "Close the lid whenever. Opening it again turns me off."
                            };
                            notify("Armed", body);
                        }
                    }
                    UserEvent::ArmFailed(err) => {
                        if let Some(a) = active.take() {
                            let _ = a.thread.join();
                        }
                        ui.show(Mood::Napping);
                        notify("Nope, not arming", &err);
                    }
                    UserEvent::Lid => {
                        if let Some(a) = active.as_ref().filter(|a| !a.standing_down) {
                            ui.show(armed_mood(a.keeps()));
                        }
                    }
                    UserEvent::Disarmed(reason) => {
                        if let Some(a) = active.take() {
                            let _ = a.thread.join();
                        }
                        ui.show(Mood::Napping);
                        if let Some((title, body)) = cheeky(&reason) {
                            notify(title, &body);
                        }
                    }
                }
            }
            // macOS is quitting the app, for example at logout: put lid sleep
            // back before the process ends.
            Event::LoopDestroyed => {
                if let Some(a) = active.take() {
                    a.stop_now_and_wait();
                }
            }
            _ => {}
        }
    })
}

/// Start a session on a worker thread. The worker reports back through the
/// event loop; dropping the session at the end of the thread restores lid
/// sleep.
fn arm(proxy: &EventLoopProxy<UserEvent>, keep: bool) -> Active {
    let stop = Arc::new(AtomicU8::new(stop_code(Stop::No)));
    let worker_stop = Arc::clone(&stop);
    let keep = Arc::new(AtomicBool::new(keep));
    let worker_keep = Arc::clone(&keep);
    let proxy = proxy.clone();
    let thread = std::thread::spawn(move || {
        let opts = ArmOptions { keep: worker_keep, ..ArmOptions::default() };
        let session = match session::start(&opts) {
            Ok(s) => s,
            Err(e) => {
                let _ = proxy.send_event(UserEvent::ArmFailed(e));
                return;
            }
        };
        let _ = proxy.send_event(UserEvent::Armed);
        let reason = session::run(
            &session,
            &opts,
            || match worker_stop.load(Ordering::Relaxed) {
                0 => Stop::No,
                1 => Stop::Graceful,
                _ => Stop::Now,
            },
            |_, _| {
                let _ = proxy.send_event(UserEvent::Lid);
            },
        );
        drop(session);
        let _ = proxy.send_event(UserEvent::Disarmed(reason));
    });
    Active { stop, thread, keep, announce: false, standing_down: false }
}

fn cheeky(reason: &Reason) -> Option<(&'static str, String)> {
    match reason {
        Reason::Stopped => None,
        Reason::LidOpened => Some((
            "Welcome back",
            "I'm off duty. Close the lid now and your Mac sleeps like normal.".into(),
        )),
        Reason::Hot(_) => Some((
            "Too toasty",
            "Things got hot under the lid, so I let your Mac sleep and cool off.".into(),
        )),
        Reason::Battery(p) => Some((
            "Running on fumes",
            format!("Battery's at {p}%. I'm tapping out before it hits zero."),
        )),
        Reason::ClamshellStarted => Some((
            "Two's a crowd",
            "Clamshell showed up and wants the same job. I'm out.".into(),
        )),
    }
}

fn notify(title: &str, body: &str) {
    let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!(
        "display notification \"{}\" with title \"lidawake\" subtitle \"{}\"",
        quote(body),
        quote(title)
    );
    let _ = Command::new("/usr/bin/osascript").args(["-e", &script]).spawn();
}

/// A previous run that died with both itself and its watchdog killed (for
/// example a logout mid-session) can leave lid sleep off until reboot. If
/// nobody owns the flag right now, put it back.
fn clean_up_leftovers() {
    if !session::is_armed_anywhere() && !session::other_lid_app_running() {
        let _ = power::set_lid_sleep_disabled(false);
    }
}

fn login_agent_path() -> PathBuf {
    let home = std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into());
    PathBuf::from(home).join(format!("Library/LaunchAgents/{LOGIN_AGENT_LABEL}.plist"))
}

/// Opens at login through a per-user LaunchAgent pointing at this binary.
/// Takes effect from the next login; unchecking deletes the file.
fn set_open_at_login(on: bool) -> Result<(), String> {
    let path = login_agent_path();
    if !on {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        };
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LOGIN_AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
        <string>menubar</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#
    );
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, plist).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Picking a mode from the menu while a stand-down is pending has to win
    /// over the mode the session was started with.
    #[test]
    fn resuming_from_the_menu_takes_the_new_mode() {
        let mut a = Active {
            stop: Arc::new(AtomicU8::new(stop_code(Stop::No))),
            thread: std::thread::spawn(|| {}),
            keep: Arc::default(),
            announce: false,
            standing_down: false,
        };
        a.stand_down();
        a.resume_as(true);
        assert!(a.keeps() && !a.standing_down);
        assert_eq!(a.stop.load(Ordering::Relaxed), stop_code(Stop::No));
    }

    /// A Mac without a readable hinge sensor must not be told to use Option + close.
    #[test]
    fn option_close_is_only_suggested_where_it_works() {
        assert!(Mood::Napping.line(true).contains("Option"));
        assert!(!Mood::Napping.line(false).contains("Option"));
    }
}
