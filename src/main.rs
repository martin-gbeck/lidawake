//! lidawake: keep a MacBook awake with the lid closed, on battery or power,
//! with or without external displays. A menu bar app when launched from
//! Lidawake.app, a CLI otherwise. Safety model in `session.rs`.

mod displays;
mod gesture;
mod menubar;
mod power;
mod session;

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use session::ArmOptions;

const USAGE: &str = "\
lidawake: keep this Mac awake with the lid closed

USAGE:
    lidawake arm [OPTIONS]   Stay awake through one lid close, off again on open
    lidawake menubar         Run as a menu bar app
    lidawake status          Show lid, display, battery, thermal state
    lidawake restore         Force lid sleep back on (after a crash)

OPTIONS:
    --min-battery N   Disarm when on battery below N percent (default 10)
    --keep            Stay armed across lid opens until Ctrl+C";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("arm") => parse_arm_options(&args[1..]).and_then(arm),
        Some("menubar") => menubar::run(),
        Some("status") => {
            status();
            Ok(())
        }
        Some("restore") => session::restore().map(|()| {
            println!("Lid sleep is on. Closing the lid will sleep the Mac as normal.");
        }),
        Some("__watchdog") => {
            session::watchdog(&args[1..]);
            Ok(())
        }
        None if launched_from_app_bundle() => menubar::run(),
        _ => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("lidawake: {e}");
            ExitCode::FAILURE
        }
    }
}

fn launched_from_app_bundle() -> bool {
    std::env::current_exe().is_ok_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"))
}

fn parse_arm_options(args: &[String]) -> Result<ArmOptions, String> {
    let mut opts = ArmOptions::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--keep" => opts.keep.store(true, Ordering::Relaxed),
            "--min-battery" => {
                let n = args.next().ok_or("--min-battery needs a number")?;
                opts.min_battery = match n.parse() {
                    Ok(n @ 0..=100) => n,
                    _ => return Err(format!("--min-battery takes 0-100, got {n}")),
                };
            }
            other => return Err(format!("unexpected argument: {other}\n\n{USAGE}")),
        }
    }
    Ok(opts)
}

fn arm(opts: ArmOptions) -> Result<(), String> {
    let stop = Arc::new(AtomicBool::new(false));
    for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT] {
        signal_hook::flag::register(sig, Arc::clone(&stop)).map_err(|e| e.to_string())?;
    }
    let session = session::start(&opts)?;
    let floor = opts.min_battery;
    if opts.keep.load(Ordering::Relaxed) {
        println!("Armed until Ctrl+C. Close the lid whenever (battery floor {floor}%).");
    } else {
        println!("Armed for one lid close. Opening the lid again turns it off (battery floor {floor}%).");
    }
    let reason = session::run(
        &session,
        &opts,
        || if stop.load(Ordering::Relaxed) { session::Stop::Now } else { session::Stop::No },
        |closed, external| {
            let lid = if closed { "closed" } else { "opened" };
            println!("Lid {lid}, {external} external display(s).");
        },
    );
    drop(session);
    println!("Disarmed: {}. Lid sleep is back on.", reason.plain());
    Ok(())
}

fn status() {
    // Exit quietly when piped into `head` rather than panicking on EPIPE.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let armed = if session::is_armed_anywhere() { "yes" } else { "no" };
    let lid = match power::lid_closed() {
        Some(true) => "closed",
        Some(false) => "open",
        None => "unknown",
    };
    println!("lidawake armed:     {armed}");
    match gesture::LidAngleSensor::open().and_then(|s| s.degrees()) {
        Some(d) => println!("Lid:                {lid}, {d}°"),
        None => println!("Lid:                {lid}"),
    }
    println!("External displays:  {}", displays::external_count());
    match power::battery() {
        Some(b) => println!(
            "Battery:            {}% on {}",
            b.percent,
            if b.on_battery { "battery" } else { "power" }
        ),
        None => println!("Battery:            none"),
    }
    match power::thermal_pressure() {
        Some(level) => println!("Thermal pressure:   {}", power::thermal_label(level)),
        None => println!("Thermal pressure:   unknown"),
    }
    if session::other_lid_app_running() {
        println!("\nClamshell.app is running and controls the same setting.");
    }
}
