//! A pretend keyboard and controller that behave like the real ones, for tests
//! and for running the window on other systems.

use crate::binding::MOUSE;
use crate::config::Config;
use crate::engine::{Connection, Handle, Link, Pad, PadInfo, Phase, Platform};
use crate::report::Frame;
use crate::stick::Output;
use anyhow::{ensure, Result};
use std::sync::{mpsc::RecvTimeoutError, Arc, Mutex};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

const KEYS: usize = 6;
/// The keyboard's number, the scan code and the name of each key.
const LIST: [(u16, u16, &str); KEYS] = [
    (0x12, 0x11, "W"), (0x1F, 0x1E, "A"), (0x20, 0x1F, "S"), (0x21, 0x20, "D"),
    (0x3D, 0x39, "Space"), (0x25, 0x2A, "Left Shift"),
];

#[derive(Default)]
struct State {
    depth: [f32; KEYS],
    pad: Output,
    real: Option<Output>,
    unplugged: bool,
    wireless: bool,
    escape: bool,
    mouse: Vec<u16>,
}

#[derive(Clone, Default)]
pub struct Sim(Arc<Mutex<State>>);

impl Sim {
    /// Hold exactly these keys, by index: W, A, S, D, Space, Shift.
    pub fn hold(&self, keys: &[(usize, f32)]) {
        let mut s = self.0.lock().unwrap();
        s.depth = [0.0; KEYS];
        keys.iter().for_each(|(k, d)| s.depth[*k] = *d);
    }
    pub fn pad(&self) -> Output {
        self.0.lock().unwrap().pad
    }
    pub fn real(&self, o: Output) {
        self.0.lock().unwrap().real = Some(o);
    }
    pub fn unplug(&self, yes: bool) {
        self.0.lock().unwrap().unplugged = yes;
    }
    /// Hold exactly these mouse buttons.
    pub fn click(&self, buttons: &[u16]) {
        self.0.lock().unwrap().mouse = buttons.to_vec();
    }
    pub fn wireless(&self, yes: bool) {
        self.0.lock().unwrap().wireless = yes;
    }
    fn connection(&self) -> Connection {
        if self.0.lock().unwrap().wireless { Connection::Receiver } else { Connection::Cable }
    }
    pub fn escape(&self) {
        self.0.lock().unwrap().escape = true;
    }
}

/// Which key is being streamed, the last depths, and when the next report is due.
#[derive(Default)]
struct Stream {
    key: usize,
    asked: Option<usize>,
    on: bool,
    depth: [u16; KEYS],
    next: Option<Instant>,
}

struct SimLink(Sim, Mutex<Stream>);

impl Link for SimLink {
    fn connection(&self) -> Connection {
        self.0.connection()
    }

    fn send(&self, commands: &[Vec<u8>]) -> Result<()> {
        for c in commands.iter().filter(|c| c[1..3] == [0x51, 0x61]) {
            let mut s = self.1.lock().unwrap();
            s.on = true;
            s.asked = LIST.iter().position(|k| k.0 == c[5] as u16);
        }
        Ok(())
    }

    /// Silent until asked, then one key per report, about every 10 ms: the key
    /// asked for, or else the most recently pressed one.
    fn recv(&self, wait: Duration) -> Result<Frame, RecvTimeoutError> {
        let state = self.0 .0.lock().unwrap();
        if state.unplugged {
            return Err(RecvTimeoutError::Disconnected);
        }
        let depth = state.depth.map(|d| if d > 0.0 { (36.0 + d * 314.0) as u16 } else { 0 });
        drop(state);
        let mut s = self.1.lock().unwrap();
        if s.on && s.next.is_none_or(|t| Instant::now() >= t) {
            if let Some(k) = (0..KEYS).find(|&k| s.depth[k] == 0 && depth[k] > 0) {
                s.key = k;
            }
            let k = s.asked.unwrap_or(s.key);
            let ended = s.depth[k] > 0;
            s.depth = depth;
            if depth[k] > 0 || ended {
                s.next = Some(Instant::now() + Duration::from_millis(10));
                let mut data = vec![0u8; 21];
                data[..2].copy_from_slice(&[0x03, 0x7E]);
                data[2..4].copy_from_slice(&LIST[k].0.to_le_bytes());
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
    fn set(&mut self, keys: Output, combine: bool) -> Result<PadInfo> {
        let mut s = self.0.lock().unwrap();
        let real = s.real.filter(|_| combine);
        s.pad = real.map_or(keys, |r| keys.plus(r));
        Ok(PadInfo { slot: Some(0), real: real.map(|_| 1), output: s.pad })
    }
}

impl Platform for Sim {
    fn keyboard(&self, _: &Config) -> Option<Connection> {
        let there = !self.0.lock().unwrap().unplugged;
        there.then(|| self.connection())
    }
    fn driver_present(&self) -> bool {
        true
    }
    fn open_keyboard(&self, cfg: &Config) -> Result<Box<dyn Link>> {
        ensure!(self.keyboard(cfg).is_some(), "Keyboard not found.");
        Ok(Box::new(SimLink(self.clone(), Mutex::default())))
    }
    fn open_pad(&self) -> Result<Box<dyn Pad>> {
        Ok(Box::new(self.clone()))
    }
    fn take_keys(&self, _: &[u16], _: bool) -> Result<()> {
        Ok(())
    }
    fn release_keys(&self) {}
    fn down(&self, scan: u16) -> bool {
        let s = self.0.lock().unwrap();
        if scan >= MOUSE {
            return s.mouse.contains(&(scan - MOUSE));
        }
        LIST.iter().position(|k| k.1 == scan).is_some_and(|k| s.depth[k] > 0.3)
    }
    fn paused(&self) -> bool {
        // Stands in for Ctrl+F9.
        std::path::Path::new("/tmp/azoth-pad-sim/paused").exists()
    }
    fn catch_key(&self) -> Result<()> {
        self.0.lock().unwrap().escape = false;
        Ok(())
    }
    fn caught_key(&self) -> Option<u16> {
        let s = self.0.lock().unwrap();
        if s.escape {
            return Some(0x01);
        }
        s.depth.iter().position(|d| *d > 0.3).map(|k| LIST[k].1)
    }
    fn key_name(&self, scan: u16) -> String {
        LIST.iter().find(|k| k.1 == scan).map_or("?", |k| k.2).into()
    }
}

/// Fingers for the simulator: circles the stick, pulls a trigger, and answers
/// when a key has to be chosen.
pub fn autopilot(sim: Sim, engine: Handle) {
    sim.real(Output { right: (0.4, 0.5), ..Output::default() });
    thread::spawn(move || {
        let start = Instant::now();
        loop {
            let t = start.elapsed().as_secs_f32();
            match engine.status().phase {
                Phase::Binding { left, .. } if left < 4.0 => sim.hold(&[(4, 0.9)]),
                Phase::Running | Phase::Watching => {
                    let (x, y) = (t.cos() * 0.8, t.sin() * 0.8);
                    sim.hold(&[(0, y.max(0.0)), (1, (-x).max(0.0)), (2, (-y).max(0.0)), (3, x.max(0.0)),
                        (4, (t * 1.7).sin().max(0.0))]);
                }
                _ => sim.hold(&[]),
            }
            sleep(Duration::from_millis(1));
        }
    });
}
