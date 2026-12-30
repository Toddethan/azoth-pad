//! The real keyboard, controller driver and keyboard hook.

use crate::{hid, keys, log};
use anyhow::{anyhow, Result};
use azoth_pad::config::Config;
use azoth_pad::engine::{Link, Pad, Platform};
use azoth_pad::stick::{to_axis, Side};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use vigem_client::{Client, TargetId, XGamepad, Xbox360Wired};

static KEYBOARD_LOGGED: AtomicBool = AtomicBool::new(false);
static DRIVER_LOGGED: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
pub struct Windows {
    hooked: AtomicBool,
}

struct XboxPad {
    target: Xbox360Wired<Client>,
    sent: XGamepad,
}

impl Pad for XboxPad {
    fn set(&mut self, side: Side, x: f32, y: f32) -> Result<()> {
        let mut state = XGamepad::default();
        match side {
            Side::Left => (state.thumb_lx, state.thumb_ly) = (to_axis(x), to_axis(y)),
            Side::Right => (state.thumb_rx, state.thumb_ry) = (to_axis(x), to_axis(y)),
        }
        if state != self.sent {
            self.target.update(&state).map_err(|e| anyhow!("The controller stopped working ({e:?})."))?;
            self.sent = state;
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
        Ok(Box::new(XboxPad { target, sent: XGamepad::default() }))
    }

    fn set_active(&self, active: bool, block_keys: bool) -> Result<()> {
        if active && !self.hooked.load(Relaxed) {
            keys::install()?;
            self.hooked.store(true, Relaxed);
        }
        keys::BLOCK.store(block_keys, Relaxed);
        if keys::ACTIVE.swap(active, Relaxed) != active {
            keys::PAUSED.store(false, Relaxed);
        }
        Ok(())
    }

    fn keys_down(&self) -> [bool; 4] {
        keys::down()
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
