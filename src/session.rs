//! One armed session, shared by the CLI and the menu bar app.
//!
//! Safety model. Disabling lid sleep is a global kernel flag that outlives
//! this process, so it is restored on every exit path:
//!   1. normal disarm, Ctrl+C, SIGTERM, SIGHUP: `run` returns and the
//!      session is dropped, which restores it;
//!   2. panic: `Session::drop` restores it;
//!   3. SIGKILL or crash: a detached watchdog process notices the armed
//!      process is gone within a second and restores it;
//!   4. both killed: `lidawake restore`, the menu bar app's next launch, or a
//!      reboot resets it.
//! While armed it also disarms itself on heavy thermal pressure and when the
//! battery drops below a floor, so a closed Mac in a bag cannot cook itself
//! or run flat.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use crate::displays;
use crate::power::{self, IdleSleepAssertion, PowerTransitionAssertion};

const TICK: Duration = Duration::from_millis(500);
pub const DEFAULT_MIN_BATTERY: i64 = 10;
/// Disarm at "heavy" thermal pressure, the level ProcessInfo calls `.serious`.
const MAX_THERMAL: u64 = 2;

pub struct ArmOptions {
    pub min_battery: i64,
    /// Stay armed after the lid reopens. Off by default: one close, one session.
    /// Shared, so the menu can change it while the session runs.
    pub keep: Arc<AtomicBool>,
}

impl Default for ArmOptions {
    fn default() -> Self {
        Self { min_battery: DEFAULT_MIN_BATTERY, keep: Arc::default() }
    }
}

/// What the owner of a running session wants, polled every tick.
#[derive(Clone, Copy, PartialEq)]
pub enum Stop {
    /// Keep going.
    No,
    /// Stand down, but if the Mac is docked with the lid shut, wait until the
    /// lid opens or the cable comes out. Restoring lid sleep in that state
    /// makes macOS re-check the shut lid and blink the monitors off and on,
    /// while it stays awake there anyway.
    Graceful,
    /// Stand down right now (quit, Ctrl+C).
    Now,
}

/// Why a session ended.
pub enum Reason {
    Stopped,
    LidOpened,
    Hot(&'static str),
    Battery(i64),
    ClamshellStarted,
}

impl Reason {
    pub fn plain(&self) -> String {
        match self {
            Reason::Stopped => "stopped".into(),
            Reason::LidOpened => "lid opened".into(),
            Reason::Hot(level) => format!("thermal pressure {level}, letting the Mac cool"),
            Reason::Battery(p) => format!("battery at {p}%"),
            Reason::ClamshellStarted => "Clamshell.app started and controls the same setting".into(),
        }
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into()))
}

fn state_dir() -> PathBuf {
    home().join("Library/Application Support/lidawake")
}

pub fn log(line: &str) {
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(home().join("Library/Logs/lidawake.log"))
    {
        let _ = writeln!(f, "{} {line}", timestamp());
    }
}

fn timestamp() -> String {
    let out = Command::new("/bin/date").arg("+%Y-%m-%d %H:%M:%S").output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

/// Exclusive lock held for the whole armed session. Prevents two sessions
/// fighting over the global flag, and tells the watchdog whether a newer
/// session already owns it.
pub fn try_lock() -> Result<Option<File>, String> {
    let dir = state_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join("lock"))
        .map_err(|e| format!("cannot open lock file: {e}"))?;
    let got = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    Ok(got.then_some(file))
}

pub fn is_armed_anywhere() -> bool {
    matches!(try_lock(), Ok(None))
}

pub fn other_lid_app_running() -> bool {
    Command::new("/usr/bin/pgrep")
        .args(["-x", "Clamshell"])
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// An armed session. Dropping it restores lid sleep, so a panic anywhere in
/// the loop still leaves the Mac in its normal state.
pub struct Session {
    _lock: File,
    // Fields drop after `Drop::drop` runs, so lid sleep is restored before
    // these assertions are released.
    _assertion: IdleSleepAssertion,
    _transition: PowerTransitionAssertion,
    watchdog: Child,
}

impl Drop for Session {
    fn drop(&mut self) {
        let restored = power::set_lid_sleep_disabled(false);
        // Stop the watchdog only after restoring, so there is no window in
        // which nobody is responsible for the flag.
        let _ = self.watchdog.kill();
        let _ = self.watchdog.wait();
        match restored {
            Ok(()) => log("disarmed, lid sleep restored"),
            Err(e) => {
                log(&format!("restore failed on disarm: {e}"));
                eprintln!("lidawake: could not restore lid sleep ({e}). Run `lidawake restore` or reboot.");
            }
        }
    }
}

/// Check it is safe to arm, then arm. Lid sleep is off once this returns Ok.
pub fn start(opts: &ArmOptions) -> Result<Session, String> {
    if other_lid_app_running() {
        return Err("Clamshell.app is running and controls the same setting. Quit it first.".into());
    }
    let lock = try_lock()?.ok_or("another lidawake session is already armed")?;
    if let Some(b) = power::battery() {
        if b.on_battery && b.percent <= opts.min_battery {
            return Err(format!("battery at {}%, below the {}% floor", b.percent, opts.min_battery));
        }
    }
    if let Some(level) = power::thermal_pressure() {
        if level >= MAX_THERMAL {
            return Err(format!("thermal pressure is {}, too hot to arm", power::thermal_label(level)));
        }
    }

    // Watchdog first, so it is already guarding when the flag flips.
    let mut watchdog = spawn_watchdog()?;
    let assertions = IdleSleepAssertion::take().and_then(|a| Ok((a, PowerTransitionAssertion::take()?)));
    let (assertion, transition) = match assertions {
        Ok(pair) => pair,
        Err(e) => {
            let _ = watchdog.kill();
            let _ = watchdog.wait();
            return Err(e);
        }
    };
    let session = Session { _lock: lock, _assertion: assertion, _transition: transition, watchdog };
    // The kernel accepting the call is the only confirmation available:
    // AppleClamshellCausesSleep is only recomputed on the next lid event.
    power::set_lid_sleep_disabled(true)?;
    log("armed");
    Ok(session)
}

/// Lid shut, on power, external display connected: macOS keeps the Mac
/// awake here by itself.
fn docked_shut() -> bool {
    power::lid_closed() == Some(true)
        && power::battery().is_none_or(|b| !b.on_battery)
        && displays::external_count() > 0
}

/// Watch the armed session until something ends it. `should_stop` is polled
/// every tick; `on_lid` hears every lid open or close with the number of
/// external displays at that moment.
pub fn run(
    _session: &Session,
    opts: &ArmOptions,
    should_stop: impl Fn() -> Stop,
    mut on_lid: impl FnMut(bool, usize),
) -> Reason {
    let mut was_closed = power::lid_closed().unwrap_or(false);
    let mut ticks: u32 = 0;
    let mut waiting = false;
    let reason = loop {
        match should_stop() {
            Stop::Now => break Reason::Stopped,
            Stop::Graceful if !docked_shut() => break Reason::Stopped,
            Stop::Graceful => {
                if !waiting {
                    log("standing down once the lid opens or the cable comes out");
                    waiting = true;
                }
                sleep(TICK);
                continue;
            }
            Stop::No => waiting = false,
        }
        if let Some(level) = power::thermal_pressure() {
            if level >= MAX_THERMAL {
                break Reason::Hot(power::thermal_label(level));
            }
        }
        if let Some(b) = power::battery() {
            if b.on_battery && b.percent <= opts.min_battery {
                break Reason::Battery(b.percent);
            }
        }
        ticks += 1;
        if ticks % 20 == 0 && other_lid_app_running() {
            break Reason::ClamshellStarted;
        }

        let closed = power::lid_closed().unwrap_or(false);
        if closed != was_closed {
            let external = displays::external_count();
            on_lid(closed, external);
            // With an external display macOS moves everything there and turns
            // the panel off itself. Without one the panel would stay lit under
            // the lid, so turn the displays off.
            if closed && external == 0 {
                displays::sleep_now();
            }
            if !closed && !opts.keep.load(Ordering::Relaxed) {
                break Reason::LidOpened;
            }
            was_closed = closed;
        }
        sleep(TICK);
    };
    log(&format!("ending session: {}", reason.plain()));
    reason
}

fn spawn_watchdog() -> Result<Child, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.arg("__watchdog")
        .arg(std::process::id().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // New session: Ctrl+C or a closed terminal must not take the watchdog
    // down together with the process it is guarding.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn().map_err(|e| format!("could not start watchdog: {e}"))
}

/// Runs detached. Waits for the armed process to die; if it died without
/// releasing the session (SIGKILL, crash), restores lid sleep.
pub fn watchdog(args: &[String]) {
    let Some(pid) = args.first().and_then(|p| p.parse::<i32>().ok()) else { return };
    while unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) {
        sleep(Duration::from_secs(1));
    }
    // A clean disarm kills this process before it gets here. Reaching this
    // point means the session died uncleanly. If a new session already holds
    // the lock it owns the flag, so leave it alone.
    match try_lock() {
        Ok(Some(_lock)) => match power::set_lid_sleep_disabled(false) {
            Ok(()) => log(&format!("watchdog: pid {pid} died while armed, lid sleep restored")),
            Err(e) => log(&format!("watchdog: restore failed: {e}")),
        },
        _ => log("watchdog: a newer session owns the lock, leaving it"),
    }
}

/// Put lid sleep back on unless a live session owns it.
pub fn restore() -> Result<(), String> {
    if is_armed_anywhere() {
        return Err("a lidawake session is armed; disarm it instead".into());
    }
    power::set_lid_sleep_disabled(false)
}
