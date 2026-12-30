//! A pretend keyboard and controller, for tests and for running the window on
//! other systems. Reports look like the
//! real ones: `03 7E <key> 00 <depth, 16-bit, 0.01 mm>`.

use crate::config::Config;
use crate::decode::Frame;
use crate::engine::{Handle, Link, Pad, Phase, Platform};
use crate::stick::Side;
use anyhow::{ensure, Result};
use std::sync::{mpsc::RecvTimeoutError, Arc, Mutex};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

#[derive(Default)]
struct State {
    depth: [f32; 4],
    pad: (f32, f32),
    unplugged: bool,
    manual: bool,
}

#[derive(Clone, Default)]
pub struct Sim(Arc<Mutex<State>>);

impl Sim {
    pub fn press(&self, depth: [f32; 4]) {
        self.0.lock().unwrap().depth = depth;
    }
    pub fn pad(&self) -> (f32, f32) {
        self.0.lock().unwrap().pad
    }
    /// Take over from the autopilot.
    pub fn hold(&self, depth: [f32; 4]) {
        let mut s = self.0.lock().unwrap();
        (s.manual, s.depth) = (true, depth);
    }
    pub fn unplug(&self, yes: bool) {
        self.0.lock().unwrap().unplugged = yes;
    }
}

const IDS: [u8; 4] = [0x12, 0x1F, 0x20, 0x21];

/// Which key is being streamed, the last depths, and when the next report is due.
#[derive(Default)]
struct Stream {
    key: usize,
    asked: Option<usize>,
    on: bool,
    depth: [u16; 4],
    next: Option<Instant>,
}

struct SimLink(Sim, Mutex<Stream>);

impl Link for SimLink {
    fn send(&self, commands: &[Vec<u8>]) -> Result<()> {
        for c in commands.iter().filter(|c| c[1..3] == [0x51, 0x61]) {
            let mut s = self.1.lock().unwrap();
            s.on = true;
            s.asked = IDS.iter().position(|&id| id == c[5]);
        }
        Ok(())
    }

    /// Like the keyboard: silent until asked, then one key per report, about
    /// every 10 ms: the key asked for, or else the most recently pressed one.
    fn recv(&self, wait: Duration) -> Result<Frame, RecvTimeoutError> {
        let state = self.0 .0.lock().unwrap();
        if state.unplugged {
            return Err(RecvTimeoutError::Disconnected);
        }
        let depth = state.depth.map(|d| (d * 350.0) as u16);
        drop(state);
        let mut s = self.1.lock().unwrap();
        if s.on && s.next.is_none_or(|t| Instant::now() >= t) {
            if let Some(k) = (0..4).find(|&k| s.depth[k] == 0 && depth[k] > 0) {
                s.key = k;
            }
            let k = s.asked.unwrap_or(s.key);
            let ended = s.depth[k] > 0;
            s.depth = depth;
            if depth[k] > 0 || ended {
                s.next = Some(Instant::now() + Duration::from_millis(10));
                let mut data = vec![0u8; 21];
                (data[0], data[1], data[2]) = (0x03, 0x7E, IDS[k]);
                data[4..6].copy_from_slice(&depth[k].to_le_bytes());
                return Ok(Frame { usage_page: 0xFFC0, usage: 1, data });
            }
        }
        drop(s);
        sleep(wait);
        Err(RecvTimeoutError::Timeout)
    }
}

impl Pad for Sim {
    fn set(&mut self, _: Side, x: f32, y: f32) -> Result<()> {
        self.0.lock().unwrap().pad = (x, y);
        Ok(())
    }
}

impl Platform for Sim {
    fn keyboard_present(&self, _: &Config) -> bool {
        !self.0.lock().unwrap().unplugged
    }
    fn driver_present(&self) -> bool {
        true
    }
    fn open_keyboard(&self, cfg: &Config) -> Result<Box<dyn Link>> {
        ensure!(self.keyboard_present(cfg), "Keyboard not found. Connect it by USB cable.");
        Ok(Box::new(SimLink(self.clone(), Mutex::default())))
    }
    fn open_pad(&self) -> Result<Box<dyn Pad>> {
        Ok(Box::new(self.clone()))
    }
    fn set_active(&self, _: bool, _: bool) -> Result<()> {
        Ok(())
    }
    fn keys_down(&self) -> [bool; 4] {
        self.0.lock().unwrap().depth.map(|d| d > 0.3)
    }
    fn paused(&self) -> bool {
        false
    }
}

/// Fingers for the simulator: follows key setup, and stirs the stick otherwise.
pub fn autopilot(sim: Sim, engine: Handle, press: Duration) {
    thread::spawn(move || {
        let start = Instant::now();
        loop {
            if sim.0.lock().unwrap().manual {
                sleep(Duration::from_millis(5));
                continue;
            }
            sim.press(match engine.status().phase {
                Phase::LearnPress { key, left } => {
                    let t = left / press.as_secs_f32();
                    let mut d = [0.0; 4];
                    d[key] = ((t.min(1.0 - t) - 0.1) * 4.0).clamp(0.0, 1.0);
                    d
                }
                Phase::Running => {
                    let t = start.elapsed().as_secs_f32();
                    let (x, y) = (t.cos() * 0.7, t.sin() * 0.7);
                    [y.max(0.0), (-x).max(0.0), (-y).max(0.0), x.max(0.0)]
                }
                _ => [0.0; 4],
            });
            sleep(Duration::from_millis(1));
        }
    });
}
