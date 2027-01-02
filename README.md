# Azoth Pad

A Windows app that turns keys on a ROG Azoth 96 HE into an Xbox controller, using how far each key is pressed. Any key or mouse button can be any part of the controller, and a real controller can be combined with them.

## Get it

Download `azoth-pad.exe` from the [latest release](https://github.com/Toddethan/azoth-pad/releases/latest) and open it. **Check for updates** in the app installs newer versions.

The app isn't signed, so Windows may warn you the first time.

1. If the app says the driver is missing, press **Install driver**.
2. Connect the keyboard by USB cable, or plug in its wireless receiver and set the keyboard to 2.4 GHz. Bluetooth doesn't work. Close ASUS Gear Link, which sends the same commands. **Connection** picks one if both are plugged in.
3. Press **Start**. W, A, S and D move the left stick.
4. To change a key, press **Stop**, click it in the picture, then press the new one, or click the box that appears with a mouse button. **+** is a free spot. The **Buttons** tab has everything besides sticks and triggers.

**On/off keys** ignores depth. Ctrl+F9 pauses and resumes the keys, even inside a game.

**Key travel** shows how far every key is down, in millimetres, with or without the controller running. The dashed lines are where the output starts and where it is full. The solid line is the deepest point of the press.

Each stick and trigger has its own **Response**.

## With a real controller

Tick **Combine it with my keys** to have a game see both as one player. Games usually treat the first controller as player 1, so the order matters:

1. Turn the real controller off or unplug it.
2. Press **Start**.
3. Turn the controller on, then open the game.

- It has to be an Xbox controller, or one that acts like it. PlayStation controllers don't work here yet.
- The game can still see the real controller as a second one. In games with split screen, pressing its Menu button may add a second player.
- Vibration isn't passed on.
- If buttons get stuck, turn off Steam Input for the game. It can create another virtual controller, which would be combined too.

## If something is wrong

- **It doesn't open:** look in `azoth-pad.log` next to the exe. Its last line shows how far startup got. With no log at all, Windows blocked the program before it ran.
- **Odd input while playing:** press Stop, then look at `capture-run.txt` (**Advanced > Open data folder**). It has the last 30 seconds of the bound keys, and nothing about other keys.
- **Record raw data** saves everything the keyboard sends for 20 seconds, including which keys you press. Don't type anything private.

## Good to know

- Windows sees an Xbox **360** controller, the Xbox type ViGEmBus offers. Games read it through XInput, the same way as an Xbox One pad.
- Bound keys are hidden from other programs while the controller is on, but some games may still see them. Mouse buttons are only hidden while the game hides the pointer, so menus stay clickable.
- Only keys on sticks and triggers use depth. Buttons, and anything on the mouse, are on or off.
- Some anti-cheat systems object to virtual controllers or keyboard hooks. Check a game's rules before using this online.
- Settings are in `%APPDATA%\azoth-pad\azoth-pad.toml`. If the keyboard isn't found, add its USB product ID to `pids` there.

## Code

Every push to `main` is built by GitHub, and published if the version in `Cargo.toml` is new. To build it yourself, run `cargo build --release` (Rust 1.95 or newer).

`ui.rs` is the window and `update.rs` the updater. `engine.rs` is the background thread. `binding.rs` says what each key does, and `stick.rs` does the maths. `colors.rs` has the color sets. `hid.rs`, `keys.rs`, `log.rs` and `windows.rs` are the Windows parts. `sim.rs` is a pretend keyboard used by `cargo test`, and by the app on other systems.

`report.rs`, `stream.rs` and `tracker.rs` handle key depth. It arrives as `03 7E <key> <depth>`, both 16-bit, in 0.01 mm steps, about every 10 ms. Over the receiver the first byte is `04`, and commands need the report ID from the receiver's descriptor. Only one key is reported at a time. `51 61 00 00 <key>` turns this on, where key 0 follows the last key pressed. With several keys down, the app asks for each in turn, so each one updates less often.

Protocol background: <https://github.com/mmorev/azoth-96-oled-proto>
