//! The background thread that reads the keyboard and drives the controller.
//! The window only sends commands to it and draws its `Status`.

use crate::config::Config;
use crate::decode::{learn, Frame, KEYS};
use crate::stick::Side;
use crate::stream::{any_key, Stream};
use crate::tracker::{held_keys, Tracker};
use anyhow::{anyhow, bail, Result};
use std::collections::VecDeque;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

/// An open keyboard.
pub trait Link {
    fn send(&self, commands: &[Vec<u8>]) -> Result<()>;
    fn recv(&self, wait: Duration) -> Result<Frame, RecvTimeoutError>;
}

/// A plugged-in virtual controller; dropping it unplugs it.
pub trait Pad {
    fn set(&mut self, side: Side, x: f32, y: f32) -> Result<()>;
}

/// What the engine needs from the operating system.
pub trait Platform: Send + 'static {
    fn keyboard_present(&self, cfg: &Config) -> bool;
    fn driver_present(&self) -> bool;
    fn open_keyboard(&self, cfg: &Config) -> Result<Box<dyn Link>>;
    fn open_pad(&self) -> Result<Box<dyn Pad>>;
    /// Hand WASD to the stick (`active`) or give it back.
    fn set_active(&self, active: bool, block_keys: bool) -> Result<()>;
    fn keys_down(&self) -> [bool; 4];
    fn paused(&self) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Start { digital: bool },
    Learn,
    Capture,
    Stop,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Idle,
    Running,
    /// Time to click over to Gear Link before key setup starts.
    LearnIntro { left: f32 },
    LearnReady { key: usize, left: f32 },
    LearnPress { key: usize, left: f32 },
    LearnWorking,
    Capturing { left: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    Info(String),
    Error(String),
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub phase: Phase,
    pub keyboard: bool,
    pub driver: bool,
    pub paused: bool,
    /// Running in analog mode, but the keyboard isn't sending depth.
    pub silent: bool,
    pub depth: [f32; 4],
    pub stick: (f32, f32),
    /// Reports received in the current recording.
    pub reports: usize,
    pub note: Option<Note>,
}

#[derive(Clone, Copy)]
pub struct Timing {
    pub intro: Duration,
    pub ready: Duration,
    pub press: Duration,
    pub capture: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        let s = Duration::from_secs;
        Self { intro: s(6), ready: s(2), press: s(6), capture: s(20) }
    }
}

struct Shared {
    status: Mutex<Status>,
    /// The counter goes up on every change.
    config: Mutex<(u64, Config)>,
    path: PathBuf,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The window's end of the engine.
#[derive(Clone)]
pub struct Handle {
    shared: Arc<Shared>,
    tx: Sender<Command>,
}

impl Handle {
    pub fn spawn(platform: impl Platform, path: PathBuf, timing: Timing) -> Self {
        let (config, note) = match Config::load(&path) {
            Ok(c) => (c, None),
            Err(e) => (Config::default(), Some(Note::Error(format!("Using default settings: {e:#}")))),
        };
        let shared = Arc::new(Shared {
            status: Mutex::new(Status { note, ..Status::default() }),
            config: Mutex::new((0, config)),
            path,
        });
        let (tx, rx) = channel();
        let engine = Engine { platform, shared: shared.clone(), rx, timing };
        thread::spawn(move || engine.run());
        Self { shared, tx }
    }

    pub fn send(&self, c: Command) {
        let _ = self.tx.send(c);
    }

    pub fn status(&self) -> Status {
        lock(&self.shared.status).clone()
    }

    pub fn config(&self) -> Config {
        lock(&self.shared.config).1.clone()
    }

    /// Change settings. They apply at once; `save` writes them to disk.
    pub fn edit(&self, change: impl FnOnce(&mut Config)) {
        let mut c = lock(&self.shared.config);
        change(&mut c.1);
        c.0 += 1;
    }

    pub fn save(&self) {
        if let Err(e) = self.config().save(&self.shared.path) {
            self.note(Some(Note::Error(format!("{e:#}"))));
        }
    }

    pub fn note(&self, note: Option<Note>) {
        lock(&self.shared.status).note = note;
    }

    pub fn folder(&self) -> &Path {
        self.shared.path.parent().unwrap_or(Path::new("."))
    }
}

struct Engine<P> {
    platform: P,
    shared: Arc<Shared>,
    rx: Receiver<Command>,
    timing: Timing,
}

/// The last 30 seconds of an analog session: keyboard reports, and what the
/// app made of them. Saved on Stop so problems can be looked into afterwards.
struct Recent {
    start: Instant,
    lines: VecDeque<(f32, String)>,
    shown: ([bool; 4], [i32; 4]),
}

impl Recent {
    fn new() -> Self {
        Self { start: Instant::now(), lines: VecDeque::new(), shown: Default::default() }
    }

    fn push(&mut self, line: String) {
        let now = self.start.elapsed().as_secs_f32();
        self.lines.push_back((now, line));
        while self.lines.front().is_some_and(|(t, _)| now - t > 30.0) || self.lines.len() > 50_000 {
            self.lines.pop_front();
        }
    }

    fn frame(&mut self, f: &Frame) {
        // C0 is constant chatter between Gear Link and the keyboard.
        if f.data.first() != Some(&0xC0) {
            let end = f.data.iter().rposition(|&b| b != 0).map_or(1, |i| i + 1);
            let hex: Vec<String> = f.data[..end].iter().map(|b| format!("{b:02X}")).collect();
            self.push(format!("{:04X} {}", f.usage_page, hex.join(" ")));
        }
    }

    fn keys(&mut self, down: [bool; 4], depth: [f32; 4]) {
        let now = (down, depth.map(|d| (d * 100.0) as i32));
        if now != self.shown {
            self.shown = now;
            let down = down.map(u8::from);
            self.push(format!("APP windows WASD {down:?} depth {:?}", now.1));
        }
    }
}

/// Why a job ended early.
enum End {
    Stopped,
    Quit,
}

type Job<T> = Result<std::result::Result<T, End>>;

impl<P: Platform> Engine<P> {
    fn run(self) {
        loop {
            {
                let cfg = self.config();
                let (keyboard, driver) =
                    (self.platform.keyboard_present(&cfg), self.platform.driver_present());
                self.update(|s| (s.keyboard, s.driver) = (keyboard, driver));
            }
            let command = match self.rx.recv_timeout(Duration::from_secs(2)) {
                Ok(c) => c,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if command != Command::Stop {
                self.update(|s| s.note = None);
            }
            let result = match command {
                Command::Start { digital } => self.drive(digital),
                Command::Learn => self.learn(),
                Command::Capture => self.capture(),
                Command::Stop => continue,
            };
            let _ = self.platform.set_active(false, false);
            self.update(|s| {
                (s.phase, s.depth, s.stick) = (Phase::Idle, [0.0; 4], (0.0, 0.0));
                (s.paused, s.silent) = (false, false);
                match &result {
                    Ok(Ok(note)) => s.note = Some(Note::Info(note.clone())),
                    Ok(Err(_)) => {}
                    Err(e) => s.note = Some(Note::Error(format!("{e:#}"))),
                }
            });
            if let Ok(Err(End::Quit)) = result {
                return;
            }
        }
    }

    fn update(&self, f: impl FnOnce(&mut Status)) {
        f(&mut lock(&self.shared.status));
    }

    fn config(&self) -> Config {
        lock(&self.shared.config).1.clone()
    }

    /// Anything the user sends during a job ends it.
    fn interrupted(&self) -> Option<End> {
        match self.rx.try_recv() {
            Ok(_) => Some(End::Stopped),
            Err(TryRecvError::Disconnected) => Some(End::Quit),
            Err(TryRecvError::Empty) => None,
        }
    }

    fn connect(&self, cfg: &Config) -> Result<Box<dyn Link>> {
        let link = self.platform.open_keyboard(cfg)?;
        link.send(&[any_key()])?;
        link.send(&cfg.commands()?.0)?;
        Ok(link)
    }

    fn drive(&self, digital: bool) -> Job<String> {
        let mut recent = Recent::new();
        let result = self.drive_recording(digital, &mut recent);
        if !recent.lines.is_empty() {
            let _ = self.write_recent(&recent);
        }
        result
    }

    fn write_recent(&self, recent: &Recent) -> Result<()> {
        let mut out = BufWriter::new(std::fs::File::create(self.dir().join("capture-run.txt"))?);
        for (t, line) in &recent.lines {
            writeln!(out, "{t:.4} {line}")?;
        }
        Ok(out.flush()?)
    }

    fn dir(&self) -> &Path {
        self.shared.path.parent().unwrap_or(Path::new("."))
    }

    fn drive_recording(&self, digital: bool, recent: &mut Recent) -> Job<String> {
        let (mut version, mut cfg) = lock(&self.shared.config).clone();
        if !digital && !cfg.ready() {
            bail!("Set up the keys first.");
        }
        let poll = cfg.commands()?.1;
        let mut link = if digital { None } else { Some(self.connect(&cfg)?) };
        let mut pad = self.platform.open_pad()?;
        self.platform.set_active(true, cfg.block_keys)?;
        self.update(|s| (s.phase, s.driver) = (Phase::Running, true));

        let mut depth = [0f32; 4];
        let mut tracker = Tracker::default();
        let mut stream = Stream::new(&cfg.keys, Instant::now());
        let mut last = Instant::now();
        let mut next_poll = last;
        let mut next_retry = last;
        loop {
            if let Some(end) = self.interrupted() {
                return Ok(Err(end));
            }
            {
                let shared = lock(&self.shared.config);
                if shared.0 != version {
                    (version, cfg) = shared.clone();
                    drop(shared);
                    stream = Stream::new(&cfg.keys, Instant::now());
                    self.platform.set_active(true, cfg.block_keys)?;
                }
            }
            let mut lost = false;
            if let Some(k) = &link {
                if !poll.is_empty() && Instant::now() >= next_poll {
                    lost = k.send(&poll).is_err();
                    next_poll = Instant::now() + Duration::from_millis(cfg.poll_ms);
                }
                // Wait briefly for one report, then take all that are queued,
                // so the stick never lags behind the keys.
                let mut wait = Duration::from_millis(1);
                for _ in 0..1000 {
                    match k.recv(wait) {
                        Ok(f) => {
                            recent.frame(&f);
                            if let Some(keys) = held_keys(&f) {
                                tracker.held(keys);
                            }
                            for r in &cfg.keys {
                                let i = KEYS.iter().position(|k| *k == r.key);
                                if let (Some(i), Some(d)) = (i, r.depth(&f)) {
                                    tracker.report(i, d, Instant::now());
                                    stream.report(i, d, Instant::now());
                                }
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => {
                            lost = true;
                            break;
                        }
                    }
                    wait = Duration::ZERO;
                }
            } else {
                sleep(Duration::from_millis(1));
            }
            let now = Instant::now();
            if lost {
                link = None;
                tracker = Tracker::default();
                stream = Stream::new(&cfg.keys, now);
                next_retry = now + Duration::from_secs(1);
            } else if link.is_none() && !digital && now >= next_retry {
                link = self.connect(&cfg).ok();
                next_retry = now + Duration::from_secs(1);
            }
            if digital {
                // Glide to full over 80 ms, so taps give small movements.
                let step = (now - last).as_secs_f32() / 0.08;
                for (d, on) in depth.iter_mut().zip(self.platform.keys_down()) {
                    *d = (*d + if on { step } else { -step }).clamp(0.0, 1.0);
                }
            } else if let Some(k) = &link {
                let windows = self.platform.keys_down();
                let mut down = tracker.down(windows, now);
                if let Some(c) = stream.next(down, now) {
                    recent.push(format!("ASK key {:02X}", c[5]));
                    // A dead link shows up as a disconnect on the next read.
                    let _ = k.send(&[c]);
                }
                for (d, a) in down.iter_mut().zip(stream.active()) {
                    *d |= a;
                }
                depth = tracker.depths(down, now);
                recent.keys(windows, depth);
            } else {
                depth = [0.0; 4];
            }
            last = now;
            let paused = self.platform.paused();
            let stick = if paused { (0.0, 0.0) } else { cfg.stick.position(depth) };
            pad.set(cfg.stick.side, stick.0, stick.1)?;
            self.update(|s| {
                (s.depth, s.stick, s.paused) = (depth, stick, paused);
                s.keyboard = digital || link.is_some();
                s.silent = !digital && link.is_some() && tracker.silent(now);
            });
        }
    }

    /// Wait out `time`, collecting reports if there is a link to read.
    fn record(
        &self,
        link: &dyn Link,
        cfg: &Config,
        time: Duration,
        phase: impl Fn(f32) -> Phase,
    ) -> Job<Vec<(f32, Frame)>> {
        let poll = cfg.commands()?.1;
        let start = Instant::now();
        let mut next_poll = start;
        let mut next_show = start;
        let mut next_ask = start;
        let mut frames = Vec::new();
        while start.elapsed() < time {
            if let Some(end) = self.interrupted() {
                return Ok(Err(end));
            }
            let now = Instant::now();
            if !poll.is_empty() && now >= next_poll {
                link.send(&poll)?;
                next_poll = now + Duration::from_millis(cfg.poll_ms);
            }
            if now >= next_ask {
                link.send(&[any_key()])?;
                next_ask = now + Duration::from_secs(5);
            }
            if now >= next_show {
                let left = time.saturating_sub(start.elapsed()).as_secs_f32();
                self.update(|s| (s.phase, s.reports) = (phase(left), frames.len()));
                next_show = now + Duration::from_millis(15);
            }
            match link.recv(Duration::from_millis(2)) {
                Ok(f) => frames.push((start.elapsed().as_secs_f32(), f)),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => bail!("The keyboard disconnected."),
            }
        }
        Ok(Ok(frames))
    }

    fn learn(&self) -> Job<String> {
        let cfg = self.config();
        let link = self.connect(&cfg)?;
        let t = self.timing;
        if let Err(end) = self.record(&*link, &cfg, t.intro, |left| Phase::LearnIntro { left })? {
            return Ok(Err(end));
        }
        let mut raw: Vec<(String, Vec<(f32, Frame)>)> = Vec::new();
        for (key, name) in KEYS.iter().enumerate() {
            // Reports from the "get ready" time are read and dropped.
            if let Err(end) = self.record(&*link, &cfg, t.ready, |left| Phase::LearnReady { key, left })? {
                return Ok(Err(end));
            }
            match self.record(&*link, &cfg, t.press, |left| Phase::LearnPress { key, left })? {
                Ok(frames) => raw.push((name.to_string(), frames)),
                Err(end) => return Ok(Err(end)),
            }
        }
        self.update(|s| s.phase = Phase::LearnWorking);
        self.write_capture("capture-learn.txt", &raw)?;
        if raw.iter().all(|(_, f)| f.is_empty()) {
            bail!("The keyboard sent no key-depth data. Check that it is on the USB cable, then try again.");
        }
        let recordings: [Vec<Frame>; 4] =
            std::array::from_fn(|i| raw[i].1.iter().map(|(_, f)| f.clone()).collect());
        let rules = learn(&recordings).map_err(|e| {
            anyhow!("Setup didn't work: {e}. Try again, pressing each key slowly all the way down and up.")
        })?;
        let cfg = {
            let mut c = lock(&self.shared.config);
            c.0 += 1;
            c.1.keys = rules;
            c.1.clone()
        };
        cfg.save(&self.shared.path)?;
        Ok(Ok("Keys are set up. Press Start to use them.".into()))
    }

    fn capture(&self) -> Job<String> {
        let cfg = self.config();
        let link = self.connect(&cfg)?;
        let frames =
            match self.record(&*link, &cfg, self.timing.capture, |left| Phase::Capturing { left })? {
                Ok(f) => f,
                Err(end) => return Ok(Err(end)),
            };
        let n = frames.len();
        self.write_capture("capture-raw.txt", &[("raw".into(), frames)])?;
        Ok(Ok(format!("Saved {n} reports to capture-raw.txt.")))
    }

    fn write_capture(&self, name: &str, parts: &[(String, Vec<(f32, Frame)>)]) -> Result<()> {
        let dir = self.dir();
        std::fs::create_dir_all(dir)?;
        let mut out = BufWriter::new(std::fs::File::create(dir.join(name))?);
        for (label, frames) in parts {
            writeln!(out, "# {label}")?;
            for (t, f) in frames {
                write!(out, "{t:.4} {:04X}:{:04X}", f.usage_page, f.usage)?;
                for b in &f.data {
                    write!(out, " {b:02X}")?;
                }
                writeln!(out)?;
            }
        }
        Ok(out.flush()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{autopilot, Sim};

    fn wait(what: &str, mut ok: impl FnMut() -> bool) {
        let start = Instant::now();
        while !ok() {
            assert!(start.elapsed() < Duration::from_secs(20), "timed out: {what}");
            sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn set_up_keys_then_drive_the_stick() {
        let dir = std::env::temp_dir().join(format!("azoth-pad-test-{}", std::process::id()));
        let ms = Duration::from_millis;
        let timing = Timing { intro: ms(20), ready: ms(200), press: ms(1200), capture: ms(100) };
        let sim = Sim::default();
        let h = Handle::spawn(sim.clone(), dir.join("azoth-pad.toml"), timing);

        // Analog is refused before setup.
        h.send(Command::Start { digital: false });
        wait("refusal", || matches!(h.status().note, Some(Note::Error(_))));

        autopilot(sim.clone(), h.clone(), timing.press);
        h.send(Command::Learn);
        wait("setup", || h.config().ready() && h.status().phase == Phase::Idle);
        assert!(matches!(h.status().note, Some(Note::Info(_))), "{:?}", h.status().note);
        assert!(Config::load(&dir.join("azoth-pad.toml")).unwrap().ready());

        // The learned range is a little off when the machine is slow, which would
        // drown the light presses below.
        h.edit(|c| c.keys.iter_mut().for_each(|r| (r.rest, r.full) = (0, 350)));

        h.send(Command::Start { digital: false });
        wait("running", || h.status().phase == Phase::Running);
        wait("partial stick", || {
            let (x, y) = sim.pad();
            let l = x.hypot(y);
            l > 0.2 && l < 0.8
        });
        sim.unplug(true);
        wait("centred after unplugging", || !h.status().keyboard && sim.pad() == (0.0, 0.0));
        sim.unplug(false);
        wait("reconnected", || h.status().keyboard && sim.pad() != (0.0, 0.0));

        // Two keys at different depths, though only one is reported at a time.
        let near = |want: [f32; 4]| {
            let d = h.status().depth;
            (0..4).all(|i| (d[i] - want[i]).abs() < 0.03)
        };
        sim.hold([0.9, 0.0, 0.0, 0.5]);
        wait("both depths", || near([0.9, 0.0, 0.0, 0.5]));
        for _ in 0..200 {
            assert!(near([0.9, 0.0, 0.0, 0.5]), "unsteady: {:?}", h.status().depth);
            sleep(Duration::from_millis(2));
        }
        // A second key touched too lightly for Windows to notice.
        sim.hold([0.0; 4]);
        wait("let go", || near([0.0; 4]));
        sim.hold([0.8, 0.0, 0.0, 0.0]);
        wait("W", || near([0.8, 0.0, 0.0, 0.0]));
        sim.hold([0.8, 0.0, 0.0, 0.15]);
        wait("light touch", || near([0.8, 0.0, 0.0, 0.15]));
        sim.hold([0.6, 0.0, 0.0, 0.15]);
        wait("W still followed", || near([0.6, 0.0, 0.0, 0.15]));
        // Easing off so far that Windows already thinks W is up (Rapid Trigger).
        sim.hold([0.2, 0.0, 0.0, 0.7]);
        wait("both follow", || near([0.2, 0.0, 0.0, 0.7]));
        sim.hold([0.6, 0.8, 0.0, 0.7]);
        wait("three keys", || near([0.6, 0.8, 0.0, 0.7]));
        sim.hold([0.0, 0.0, 0.0, 0.4]);
        wait("release", || near([0.0, 0.0, 0.0, 0.4]));
        sim.hold([0.0; 4]);
        wait("all released", || sim.pad() == (0.0, 0.0));

        h.send(Command::Stop);
        wait("stopped", || h.status().phase == Phase::Idle);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
