//! Talking to the keyboard's vendor-specific HID collections.

use anyhow::{bail, Context, Result};
use azoth_pad::{engine::Link, report::Frame};
use hidapi::{HidApi, HidDevice};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc};
use std::{thread, time::Duration};

pub const ASUS: u16 = 0x0B05;

/// Whether a matching keyboard is plugged in.
pub fn present(pids: &[u16]) -> bool {
    HidApi::new().is_ok_and(|api| {
        api.device_list().any(|d| d.vendor_id() == ASUS && pids.contains(&d.product_id()))
    })
}

/// An open keyboard. One thread per collection feeds `frames`; the channel
/// closes when the keyboard goes away.
pub struct Keyboard {
    frames: Receiver<Frame>,
    writer: Option<HidDevice>,
    stop: Arc<AtomicBool>,
}

impl Keyboard {
    pub fn open(pids: &[u16], command_usage_page: u16) -> Result<Self> {
        let api = HidApi::new()?;
        let found: Vec<_> = api
            .device_list()
            .filter(|d| d.vendor_id() == ASUS && pids.contains(&d.product_id()))
            .filter(|d| d.usage_page() >= 0xFF00)
            .collect();
        if found.is_empty() {
            bail!("Keyboard not found. Connect it by USB cable.");
        }
        let (tx, frames) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let mut writer = None;
        let mut collections = 0;
        let mut last_error = None;
        for info in found {
            let device = match info.open_device(&api) {
                Ok(d) => d,
                Err(e) => {
                    last_error = Some(e);
                    continue;
                }
            };
            collections += 1;
            if writer.is_none() && info.usage_page() == command_usage_page {
                writer = info.open_device(&api).ok();
            }
            let (tx, stop) = (tx.clone(), stop.clone());
            let (usage_page, usage) = (info.usage_page(), info.usage());
            thread::spawn(move || {
                let mut buf = [0u8; 1024];
                while !stop.load(Ordering::Relaxed) {
                    match device.read_timeout(&mut buf, 100) {
                        Ok(0) => {}
                        Ok(n) => {
                            let f = Frame { usage_page, usage, data: buf[..n].to_vec() };
                            if tx.send(f).is_err() {
                                return;
                            }
                        }
                        Err(_) => {
                            // One collection failing means the device is gone.
                            stop.store(true, Ordering::Relaxed);
                            return;
                        }
                    }
                }
            });
        }
        if collections == 0 {
            bail!("found the keyboard but could not open it: {last_error:?}");
        }
        Ok(Self { frames, writer, stop })
    }
}

impl Link for Keyboard {
    fn recv(&self, wait: Duration) -> Result<Frame, RecvTimeoutError> {
        self.frames.recv_timeout(wait)
    }

    fn send(&self, commands: &[Vec<u8>]) -> Result<()> {
        if commands.is_empty() {
            return Ok(());
        }
        let w = self.writer.as_ref().context("could not open the keyboard's command channel")?;
        for c in commands {
            w.write(c).context("sending a command to the keyboard")?;
        }
        Ok(())
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
