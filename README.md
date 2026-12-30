# Azoth Pad

A Windows app that turns W/A/S/D on a ROG Azoth 96 HE into an Xbox controller stick, using how far each key is pressed.

Key depth arrives as `03 7E <key> 00 <depth>` reports: 16-bit, in 0.01 mm steps, about every 10 ms, one key at a time. The app turns them on with `51 61 00 00 <key> 00`, the command Gear Link uses. Key 0 follows the last key pressed; with several keys down, the app asks for each in turn. Keep Gear Link closed while playing, because it sends the same command.

## Get it

Download `azoth-pad.exe` from the [latest release](https://github.com/Toddethan/azoth-pad/releases/latest) and open it. **Check for updates** in the app installs newer versions.

The app isn't signed, so Windows may warn you the first time.

1. If the app says the driver is missing, press **Install driver**.
2. Connect the keyboard by **USB cable**.
3. Choose **On/off keys** and press **Start controller**. This checks the controller without needing key depth.
4. Press **Set up keys** and follow the prompts. Close Gear Link first.
5. Choose **Analog** and press **Start controller**.

Ctrl+F9 pauses and resumes the stick, even inside a game.

## If the app doesn't open

Look in `azoth-pad.log` next to the exe. Its last line shows how far startup got. If there is no log at all, Windows blocked the program before it ran.

## If key setup finds nothing

Under **Advanced**, press **Record raw data** with Gear Link's live page open, then again with it closed. **Open data folder** shows the files. Each recording replaces the last.

- **Reports only while Gear Link is open:** Gear Link sends a command that turns the stream on. Capture it with `tools/gearlink-capture.js` (steps are at the top of the file). Find the `OUT` lines just before the `IN` lines start changing and paste their bytes into **Send once when connecting**, starting from the report ID. If Gear Link repeats a command constantly, use **Send repeatedly**. Save, close Gear Link and set up the keys again.
- **Reports, but setup fails:** the format is one it doesn't recognise. `capture-learn.txt` has the raw data needed to add it.
- **Something odd while playing:** press Stop, then look at `capture-run.txt`. It has the last 30 seconds of analog mode.
- **No reports either way:** this firmware may not send depth at all, and then no program can read it.

Only use commands you saw Gear Link send. Some others reboot the keyboard or put it in firmware-update mode. The ones known to do that are refused.

## Good to know

- Windows sees an Xbox **360** controller, the Xbox type ViGEmBus offers. Games read it through XInput, the same way as an Xbox One pad.
- WASD is hidden from other programs while the stick is on, but some games may still see the keys.
- Some anti-cheat systems object to virtual controllers or keyboard hooks. Check a game's rules before using this online.
- Settings are in `%APPDATA%\azoth-pad\azoth-pad.toml`. If the keyboard isn't found, add its USB product ID to `pids` there.

## Code

Every push to `main` is built by GitHub, and published if the version in `Cargo.toml` is new. To build it yourself, run `cargo build --release` (Rust 1.95 or newer).

`ui.rs` is the window and `update.rs` the updater. `engine.rs` is the background thread. `decode.rs` learns and reads the report format, and `stick.rs` does the stick maths. `stream.rs` asks the keyboard for depth and `tracker.rs` combines the answers. `hid.rs`, `keys.rs`, `log.rs` and `windows.rs` are the Windows parts. `sim.rs` is a pretend keyboard used by `cargo test`, and by the app on other systems.

Protocol background: <https://github.com/mmorev/azoth-96-oled-proto>
