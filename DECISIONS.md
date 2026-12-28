# Decisions

How LidAwake works, and the reason for each choice.

## Keeping the Mac awake

- **The lid switch** is IOPMrootDomain user-client selector 12 (kPMSetClamshellSleepState, 1 = lid
  sleep off, 0 = back on). It needs no root. The flag is global and survives the process that set
  it, so putting it back is the main job of the code.
- **PreventSystemSleep with SensorsActive while armed** (2026-10-16). The switch alone failed:
  unplugging a docked Mac with the lid shut turned the monitors off, and 5 s later the Mac slept
  ("Clamshell Sleep" in the pmset log, macOS's name for closed-lid sleep). `AppliesToLimitedPower`
  is refused as kIOReturnNotPrivileged, so it is left out.
- **External monitors allowed** (2026-10-15). macOS only handles a closed lid with a monitor when
  on power; LidAwake also has to work on battery.
- **No DisplayServices private framework** (2026-10-15). With no external display it runs
  `pmset displaysleepnow` when the lid closes.
- **The switch is checked by its return code only** (2026-10-15). AppleClamshellCausesSleep updates on
  the next lid event, so reading it back gave false failures.

## Safety

- **Lid sleep is restored on every exit path** (2026-10-15). Normal exit, Ctrl+C, SIGTERM and SIGHUP
  restore it in the loop, and so does macOS quitting the app, as at logout (added 2026-12-27); a panic restores it in Drop; after SIGKILL a detached watchdog restores it
  within about a second. If the watchdog is killed too, the next launch, `lidawake restore` or a
  reboot restores it. LidAwake disarms itself on heavy thermal pressure or when the battery
  reaches 10%. It refuses to arm while an app called Clamshell runs, and disarms if that starts,
  because both change the same switch.
- **One lid close per arm** (2026-10-15). Opening the lid disarms it. `--keep` stays armed.
- **Standing down while docked waits** (2026-10-16). Restoring lid sleep with the lid shut on power
  made macOS blink the monitors off and on for 3 s, so it waits until the lid opens or the cable
  comes out. Arming again meanwhile resumes.

## Controls

- **Option + close lid, with the sensor read only while Option is held** (2026-10-15). It arms when the
  lid passes below 50° during one Option hold, so typing with Option never arms it. Measured
  at 0.0% CPU when idle.
- **A shut lid reads about 358°, treated as 0** (2026-10-16), so opening the lid with Option held
  can't trip the gesture.
- **The menu suggests Option + close only where the sensor can be read** (2026-12-27). Elsewhere it
  says to click the icon.
- **App Nap opt-out** (2026-10-16). macOS napped the idle app and the Option check ran too rarely. Fixed with an
  NSProcessInfo activity plus NSAppSleepDisabled in Info.plist.
- **The icon is always visible** (2026-10-16). Regenerate it with `scripts/make_icons.py <sheet>`.

## Installing

- **Built on the user's Mac, into `~/Applications`** (2026-12-27). Neither needs an administrator, and an app
  you built yourself opens without a Gatekeeper warning.
- **The build folder is always `target/` in the repo** (2026-12-27), so a cargo setting on the
  machine can't move the program to where `install.sh` doesn't look.
- **Updating stops only the installed app** (2026-12-27), with SIGTERM, and waits for it to restore
  lid sleep before replacing it.
