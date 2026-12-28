# LidAwake

LidAwake keeps your MacBook running with the lid closed, on battery or power, with or without an
external monitor. Use it when something has to finish while you carry the laptop: a coding agent,
a download, a long export.

It is a small icon in the menu bar. It is free, needs no account, and sends nothing anywhere.

## Install

You need a MacBook with macOS 14 or later. There is no ready-made download: these steps build the
app on your own Mac. You copy a few lines into the Terminal app (press Cmd+Space, type "Terminal",
press Return) and press Return after each one.

**1. Install Apple's Command Line Tools.** Click Install in the window that opens and wait until it
is done. If it says they are already installed, go on.

```sh
xcode-select --install
```

**2. Install Rust**, the language LidAwake is written in. Press Return when it asks how to proceed.

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Already have Rust? It has to be 1.88 or later; `rustup update` gets the newest.

**3. Download and build LidAwake.** The first time takes a minute or a few.

```sh
git clone https://github.com/martin-gbeck/lidawake.git
cd lidawake
./install.sh
```

LidAwake opens when it is done. Look for a rounded square in the menu bar, at the top right of the
screen. The app is in the Applications folder inside your home folder.

**4. Start it with your Mac, if you like.** Right-click the icon and choose "Open at login".

### Does it need an administrator password?

LidAwake itself never does, neither to install nor to run. Only step 1 may ask for one, because
Apple's tools are installed for everyone who uses the Mac. If your Mac belongs to your work or
school, ask them to install the Command Line Tools and start from step 2.

## Use

- **Click the icon, then close the lid.** Your Mac keeps running. When you open the lid again,
  LidAwake switches itself off, and the next close puts the Mac to sleep as usual.
- **Or hold Option while you close the lid.** That does the same without the click. It reads the lid's
  angle sensor, which not every MacBook has. If the sensor can't be read, the first line of the
  right-click menu tells you to click the icon instead.
- **To keep it on through several closes**, right-click and choose "Stay awake until I say stop".
- **To switch it off**, click the icon again.

The icon is an empty outline when LidAwake is off and a filled face when it is on.

## Is it safe?

A closed laptop that keeps working gets warm, and nothing tells you the battery is running down.
So LidAwake switches itself off, and lets the Mac sleep, when:

- the Mac gets too hot, measured by macOS's own heat warning
- the battery drops to 10%

**Not tested yet on a real MacBook:** closing the lid with no external monitor connected, and both limits
above with the lid shut. An earlier build worked with a monitor connected, but the version these steps
install has only run on a Mac without a lid. Try it at home before you rely on it.

Heat has less room to get out of a bag, so don't leave heavy work running in one.

The setting it changes belongs to macOS and stays changed until something changes it back.
LidAwake puts it back when you open the lid, when you quit, and when it crashes: a second, tiny
process watches the first one for that. If your Mac ever stays awake when it shouldn't, quit
LidAwake and open it again, or restart the Mac. Both put the setting back.

The setting is shared by everyone logged in on the Mac, so only one user at a time should have
LidAwake open.

LidAwake uses parts of macOS that Apple doesn't document, so a macOS update can break it.

## If something goes wrong

- **The install stops with a message:** the message says what is missing. Fix that and run
  `./install.sh` again.
- **No icon in the menu bar:** on a MacBook with a notch, a full menu bar hides icons behind it.
  Quit another menu bar app and look again.
- **"Nope, not arming":** the notification says why: low battery, too hot, or
  the app Clamshell is open. It changes the same macOS setting, so quit it first.
- **No notifications:** macOS shows them as coming from Script Editor. Allow that one under System
  Settings, Notifications.
- **Anything else:** `~/Library/Logs/lidawake.log` lists what LidAwake did and when.

## Update or remove

To update, run these in Terminal:

```sh
cd ~/lidawake
git pull
./install.sh
```

To remove it, right-click the icon, untick "Open at login" and choose "Quit lidawake". Then delete
LidAwake from the Applications folder in your home folder. What is left is the `lidawake` folder
you downloaded, `~/Library/Application Support/lidawake` and `~/Library/Logs/lidawake.log`.

## Command line

The app is also a command:

```sh
~/Applications/Lidawake.app/Contents/MacOS/lidawake status
~/Applications/Lidawake.app/Contents/MacOS/lidawake arm --min-battery 20
~/Applications/Lidawake.app/Contents/MacOS/lidawake restore
```

`arm` stays on for one lid close, or until Ctrl+C with `--keep`. `restore` puts lid sleep back on.

## For developers

`install.sh` builds with the locked dependencies into `target/`, signs ad hoc and copies the app.
`LIDAWAKE_INSTALL_DIR` changes where it goes, and `LIDAWAKE_NO_OPEN=1` leaves it closed. Run the
tests with `cargo test`. How it works and why is in [DECISIONS.md](DECISIONS.md), what is untested
in [docs/status.md](docs/status.md).

## License

MIT
