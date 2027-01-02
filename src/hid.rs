//! Talking to the keyboard's vendor-specific HID collections.

use crate::log;
use anyhow::{bail, Context, Result};
use azoth_pad::config::{Config, Connect};
use azoth_pad::engine::{Connection, Link};
use azoth_pad::report::{output_report_id, Frame};
use hidapi::{DeviceInfo, HidApi, HidDevice};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc};
use std::{thread, time::Duration};

const ASUS: u16 = 0x0B05;
const CABLE: u16 = 0x1C10;
/// The keyboard's own receiver, and the ROG ones it can be paired with. The
/// first is the keyboard's wireless product ID, should it show up directly.
const RECEIVERS: [u16; 4] = [0x1C12, 0x1AD0, 0x1ACE, 0x1D54];

/// What the keyboard can be reached through.
pub fn find(cfg: &Config) -> Option<Connection> {
    HidApi::new().ok().and_then(|api| choose(&api, cfg))
}

fn connection(device: &DeviceInfo, cfg: &Config) -> Option<Connection> {
    let pid = device.product_id();
    if device.vendor_id() != ASUS || device.usage_page() < 0xFF00 {
        None
    } else if pid == CABLE || cfg.pids.contains(&pid) {
        Some(Connection::Cable)
    } else if RECEIVERS.contains(&pid) {
        Some(Connection::Receiver)
    } else {
        None
    }
}

fn choose(api: &HidApi, cfg: &Config) -> Option<Connection> {
    let has = |c| api.device_list().any(|d| connection(d, cfg) == Some(c));
    let order: &[Connection] = match cfg.connect {
        Connect::Auto => &[Connection::Cable, Connection::Receiver],
        Connect::Cable => &[Connection::Cable],
        Connect::Receiver => &[Connection::Receiver],
    };
    order.iter().copied().find(|c| has(*c))
}

/// An open keyboard. One thread per collection feeds `frames`; the channel
/// closes when the keyboard goes away.
pub struct Keyboard {
    frames: Receiver<Frame>,
    connection: Connection,
    /// Where commands go, with the report ID each place expects. More than one
    /// if several receivers are plugged in.
    writers: Vec<(HidDevice, u8)>,
    stop: Arc<AtomicBool>,
}

impl Keyboard {
    pub fn open(cfg: &Config) -> Result<Self> {
        let api = HidApi::new()?;
        let Some(way) = choose(&api, cfg) else {
            bail!(match cfg.connect {
                Connect::Auto => "Keyboard not found. Plug in its cable or its wireless receiver.",
                Connect::Cable => "No keyboard on a cable. Plug it in, or change Connection to Auto.",
                Connect::Receiver => "Wireless receiver not found. Plug it in, or change Connection to Auto.",
            });
        };
        let found: Vec<_> = api.device_list().filter(|d| connection(d, cfg) == Some(way)).collect();
        let (tx, frames) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let mut writers = Vec::new();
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
            let mut descriptor = vec![0u8; 4096];
            let n = device.get_report_descriptor(&mut descriptor).unwrap_or(0);
            let id = match (way, output_report_id(&descriptor[..n])) {
                // The keyboard's usual slot, if the descriptor can't be read.
                (Connection::Receiver, 0) => 2,
                (_, id) => id,
            };
            log::line(&format!(
                "opened {:04X} {:04X}:{:04X}, output report {id}, descriptor {n} bytes",
                info.product_id(), info.usage_page(), info.usage()
            ));
            if info.usage_page() == cfg.command_usage_page {
                if let Ok(w) = info.open_device(&api) {
                    writers.push((w, id));
                }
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
        Ok(Self { frames, connection: way, writers, stop })
    }
}

impl Link for Keyboard {
    fn connection(&self) -> Connection {
        self.connection
    }

    fn recv(&self, wait: Duration) -> Result<Frame, RecvTimeoutError> {
        self.frames.recv_timeout(wait)
    }

    fn send(&self, commands: &[Vec<u8>]) -> Result<()> {
        if commands.is_empty() {
            return Ok(());
        }
        let mut result = Err(anyhow::anyhow!("could not open the keyboard's command channel"));
        for (writer, id) in &self.writers {
            let sent = commands.iter().try_for_each(|c| {
                let mut c = c.clone();
                if c[0] == 0 {
                    c[0] = *id;
                }
                writer.write(&c).map(drop)
            });
            // One working place is enough.
            if result.is_err() {
                result = sent.context("sending a command to the keyboard");
            }
        }
        result
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
