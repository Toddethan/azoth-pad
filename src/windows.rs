//! The real keyboard, controller driver and keyboard hook.

use crate::{hid, keys, log};
use anyhow::{anyhow, Result};
use azoth_pad::config::Config;
use azoth_pad::engine::{Link, Pad, PadInfo, Platform};
use azoth_pad::stick::{from_axis, to_axis, to_trigger, Output};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};
use vigem_client::{Client, TargetId, XGamepad, Xbox360Wired};
use windows_sys::Win32::UI::Input::XboxController::{XInputGetState, XINPUT_GAMEPAD, XINPUT_STATE};

static KEYBOARD_LOGGED: AtomicBool = AtomicBool::new(false);
static DRIVER_LOGGED: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
pub struct Windows {
    hooked: AtomicBool,
}

struct XboxPad {
    target: Xbox360Wired<Client>,
    sent: XGamepad,
    slot: Option<u32>,
    real: Option<u32>,
    next_look: Instant,
}

/// The state of one of the four controllers Windows knows, if it is there.
fn read_controller(slot: u32) -> Option<XINPUT_GAMEPAD> {
    let mut state: XINPUT_STATE = unsafe { std::mem::zeroed() };
    (unsafe { XInputGetState(slot, &mut state) } == 0).then_some(state.Gamepad)
}

impl XboxPad {
    /// The real controller's state. Never the virtual one's own: that would feed
    /// it back into itself, so its slot has to be known first.
    fn read_real(&mut self) -> Option<XINPUT_GAMEPAD> {
        let own = self.slot?;
        if let Some(state) = self.real.and_then(read_controller) {
            return Some(state);
        }
        // Asking about empty slots is slow, so only do it now and then.
        self.real = None;
        if Instant::now() >= self.next_look {
            self.next_look = Instant::now() + Duration::from_secs(1);
            self.real = (0..4).find(|&i| i != own && read_controller(i).is_some());
        }
        self.real.and_then(read_controller)
    }
}

impl Pad for XboxPad {
    fn set(&mut self, keys: Output, combine: bool) -> Result<PadInfo> {
        if self.slot.is_none() && Instant::now() >= self.next_look {
            self.slot = self.target.get_user_index().ok().filter(|i| *i < 4);
            self.next_look = Instant::now() + Duration::from_millis(if self.slot.is_some() { 0 } else { 250 });
        }
        let real = if combine { self.read_real() } else { None };
        let mut output = keys;
        let mut state = XGamepad::default();
        if let Some(r) = real {
            output = keys.plus(Output {
                left: (from_axis(r.sThumbLX), from_axis(r.sThumbLY)),
                right: (from_axis(r.sThumbRX), from_axis(r.sThumbRY)),
                triggers: (r.bLeftTrigger as f32 / 255.0, r.bRightTrigger as f32 / 255.0),
                buttons: r.wButtons,
            });
        }
        state.buttons.raw = output.buttons;
        (state.thumb_lx, state.thumb_ly) = (to_axis(output.left.0), to_axis(output.left.1));
        (state.thumb_rx, state.thumb_ry) = (to_axis(output.right.0), to_axis(output.right.1));
        (state.left_trigger, state.right_trigger) = (to_trigger(output.triggers.0), to_trigger(output.triggers.1));
        if state != self.sent {
            self.target.update(&state).map_err(|e| anyhow!("The controller stopped working ({e:?})."))?;
            self.sent = state;
        }
        Ok(PadInfo { slot: self.slot, real: self.real.filter(|_| combine), output })
    }
}

impl Windows {
    fn hook(&self) -> Result<()> {
        if !self.hooked.load(Relaxed) {
            keys::install()?;
            self.hooked.store(true, Relaxed);
        }
        Ok(())
    }
}

impl Platform for Windows {
    fn keyboard_present(&self, cfg: &Config) -> bool {
        let found = hid::present(&cfg.pids);
        log::once(&KEYBOARD_LOGGED, &format!("keyboard check finished: found = {found}"));
        found
    }

    fn driver_present(&self) -> bool {
        let result = Client::connect().map(drop);
        log::once(&DRIVER_LOGGED, &format!("driver check finished: {result:?}"));
        result.is_ok()
    }

    fn open_keyboard(&self, cfg: &Config) -> Result<Box<dyn Link>> {
        Ok(Box::new(hid::Keyboard::open(&cfg.pids, cfg.command_usage_page)?))
    }

    fn open_pad(&self) -> Result<Box<dyn Pad>> {
        let client = Client::connect()
            .map_err(|_| anyhow!("The controller driver isn't installed. Use Install driver, then try again."))?;
        let mut target = Xbox360Wired::new(client, TargetId::XBOX360_WIRED);
        target.plugin().map_err(|e| anyhow!("Couldn't create the controller ({e:?})."))?;
        target.wait_ready().map_err(|e| anyhow!("Couldn't start the controller ({e:?})."))?;
        Ok(Box::new(XboxPad { target, sent: XGamepad::default(), slot: None, real: None, next_look: Instant::now() }))
    }

    fn take_keys(&self, scans: &[u16], block: bool) -> Result<()> {
        self.hook()?;
        keys::take(scans, block)?;
        if !keys::ACTIVE.swap(true, Relaxed) {
            keys::PAUSED.store(false, Relaxed);
        }
        Ok(())
    }

    fn release_keys(&self) {
        keys::ACTIVE.store(false, Relaxed);
        keys::stop_catching();
        keys::release_mouse();
    }

    fn down(&self, scan: u16) -> bool {
        keys::down(scan)
    }

    fn catch_key(&self) -> Result<()> {
        self.hook()?;
        keys::catch();
        Ok(())
    }

    fn caught_key(&self) -> Option<u16> {
        keys::caught()
    }

    fn key_name(&self, scan: u16) -> String {
        keys::name(scan)
    }

    fn paused(&self) -> bool {
        keys::PAUSED.load(Relaxed)
    }
}

/// %APPDATA%\azoth-pad\azoth-pad.toml
pub fn config_path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default();
    base.join("azoth-pad").join("azoth-pad.toml")
}

/// Runs winget in its own console. Windows asks the user to approve it.
pub fn install_driver() -> std::io::Result<()> {
    const CREATE_NEW_CONSOLE: u32 = 0x10;
    std::process::Command::new("cmd")
        .args(["/k", "winget", "install", "--id", "ViGEm.ViGEmBus", "-e"])
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map(drop)
}

pub fn open_folder(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    std::process::Command::new("explorer").arg(path).spawn().map(drop)
}
