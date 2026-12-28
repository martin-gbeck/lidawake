# Status

Decisions: `../DECISIONS.md`.

## Where it stands

Version 0.1.0, a menu bar app plus a command line. `install.sh` builds and installs it on your own Mac.
There is no release and no download.

**Closing the lid with no external monitor connected is untested with a real lid.** The code for it is
there (it turns the panel off and keeps the Mac running), but nobody has closed a MacBook on it yet.

## Only a real laptop lid can prove

The installed build has only been tested on a Mac without a lid, hinge sensor or battery. Check these on
a MacBook, in this order:

1. No external display, on battery: click the icon, close the lid, wait two minutes, open it. The
   Mac kept running and the panel was dark. Never tested.
2. The next close, with LidAwake off, puts the Mac to sleep.
3. Option + close arms it. This worked on an earlier build; not tried on a build from `install.sh`.
4. Docked, lid shut, armed, cable pulled: it stays awake. Same as 3.
5. The heat and 10% battery limits switch it off with the lid shut.
6. Which MacBooks have a readable angle sensor. Third-party reports say M1 models, and maybe M2, do not.
7. Logging out while armed: lid sleep is back afterwards. The quit path was tested with a copy that arms
   itself; a real logout was not.

## Open

- **Ctrl+Option+Cmd+L did nothing** when reported on 2026-10-16, and the cause is not found. The README
  no longer mentions it (2026-12-28); the code is still there. Checked on 2026-12-28 with a small test
  program: the same libraries and registration, without the icon or the app bundle.
  - A shortcut event posted to the program's own queue arrives and matches, so the libraries
    work together. No real keys were pressed.
  - macOS reports success even when another program already has the same shortcut. "registered ⌃⌥⌘L"
    in the log therefore does not prove that LidAwake gets the key press.

  What is left needs a real press on the MacBook. Open LidAwake, check that `~/Library/Logs/lidawake.log`
  says "registered ⌃⌥⌘L", press it once and look for "⌃⌥⌘L pressed". If that line is there, the fault is
  in arming or in the notification. If not, macOS probably never passed the press on: quit other apps
  that use the same shortcut and try again.
- **Two users logged in at once can undo each other's setting.** The lid switch belongs to the whole Mac,
  while the lock that says who owns it is per user. The README says to use it from one user at a time.

## A signed and notarized .dmg

Not made yet. It needs:

1. **A Developer ID Application certificate** with its private key in the keychain of the Mac that builds
   it. The Account Holder of a paid Apple developer team creates it. Apple does not accept an Apple
   Development certificate for notarizing.
2. **A notary login**: `xcrun notarytool store-credentials`, with an app-specific password or an App
   Store Connect API key.
3. **The packaging step**: sign with `--options runtime --timestamp`, make the `.dmg` with `hdiutil`,
   submit with `notarytool`, staple. Not written, because it can't be tested without 1 and 2.

A `.dmg` would also need a build for both Apple silicon and Intel, or a line saying which it is for.
