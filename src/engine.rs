//! The background thread that reads the keyboard and drives the controller.
//! The window only sends commands to it and draws its `Status`.

use crate::binding::{bind, Action, Binding, ACTIONS};
use crate::config::Config;
use crate::report::{key_depth, request, Frame};
use crate::stick::Output;
use crate::stream::Stream;
use crate::tracker::Tracker;
use anyhow::{bail, Result};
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

/// What came of updating the virtual controller.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PadInfo {
    /// Which controller games see it as, counted from 0.
    pub slot: Option<u32>,
    /// The real controller being combined with it.
    pub real: Option<u32>,
    pub output: Output,
}

/// A plugged-in virtual controller; dropping it unplugs it.
pub trait Pad {
    /// `combine` adds a real controller's input.
    fn set(&mut self, keys: Output, combine: bool) -> Result<PadInfo>;
}

/// What the engine needs from the operating system. Keys are scan codes.
pub trait Platform: Send + 'static {
    fn keyboard_present(&self, cfg: &Config) -> bool;
    fn driver_present(&self) -> bool;
    fn open_keyboard(&self, cfg: &Config) -> Result<Box<dyn Link>>;
    fn open_pad(&self) -> Result<Box<dyn Pad>>;
    /// Watch these keys for the controller, hiding them from others if `block`.
    fn take_keys(&self, scans: &[u16], block: bool) -> Result<()>;
    fn release_keys(&self);
    fn down(&self, scan: u16) -> bool;
    fn paused(&self) -> bool;
    /// Catch the next key press instead of passing it on.
    fn catch_key(&self) -> Result<()>;
    fn caught_key(&self) -> Option<u16>;
    fn key_name(&self, scan: u16) -> String;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Start { digital: bool },
    /// Wait for a key press and give that key this job.
    Bind(Action),
    Capture,
    Stop,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Idle,
    Running,
    Binding { action: Action, left: f32 },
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
    /// Indexed by `Action`.
    pub depth: [f32; ACTIONS],
    pub pad: PadInfo,
    /// Reports received in the current recording.
    pub reports: usize,
    pub note: Option<Note>,
}

#[derive(Clone, Copy)]
pub struct Timing {
    pub bind: Duration,
    pub capture: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self { bind: Duration::from_secs(8), capture: Duration::from_secs(20) }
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

/// Why a job ended early.
enum End {
    Stopped,
    Quit,
}

type Job<T> = Result<std::result::Result<T, End>>;

impl<P: Platform> Engine<P> {
    fn run(self) {
        loop {
            let cfg = self.config();
            let (keyboard, driver) = (self.platform.keyboard_present(&cfg), self.platform.driver_present());
            self.update(|s| (s.keyboard, s.driver) = (keyboard, driver));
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
                Command::Bind(action) => self.bind(action),
                Command::Capture => self.capture(),
                Command::Stop => continue,
            };
            self.platform.release_keys();
            let quit = matches!(result, Ok(Err(End::Quit)));
            self.update(|s| {
                *s = Status { keyboard: s.keyboard, driver: s.driver, note: s.note.take(), ..Status::default() };
                match result {
                    Ok(Ok(note)) => s.note = Some(Note::Info(note)),
                    Ok(Err(_)) => {}
                    Err(e) => s.note = Some(Note::Error(format!("{e:#}"))),
                }
            });
            if quit {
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

    fn dir(&self) -> &Path {
        self.shared.path.parent().unwrap_or(Path::new("."))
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
        link.send(&[request(0)])?;
        link.send(&cfg.commands()?.0)?;
        Ok(link)
    }

    fn drive(&self, digital: bool) -> Job<String> {
        let mut recent = Recent::new();
        let result = self.drive_recording(digital, &mut recent);
        if !recent.lines.is_empty() {
            let _ = recent.write(&self.dir().join("capture-run.txt"));
        }
        result
    }

    fn drive_recording(&self, digital: bool, recent: &mut Recent) -> Job<String> {
        let (mut version, mut cfg) = lock(&self.shared.config).clone();
        if cfg.bindings.is_empty() && !cfg.combine {
            bail!("No keys are bound yet. Click a key in the picture to choose one.");
        }
        let poll = cfg.commands()?.1;
        let mut link = if digital { None } else { Some(self.connect(&cfg)?) };
        let mut pad = self.platform.open_pad()?;
        let scans = |c: &Config| c.bindings.iter().map(|b| b.scan).collect::<Vec<_>>();
        self.platform.take_keys(&scans(&cfg), cfg.block_keys)?;
        self.update(|s| (s.phase, s.driver) = (Phase::Running, true));

        let ids = |c: &Config| c.bindings.iter().map(|b| b.key).collect::<Vec<_>>();
        let mut last = Instant::now();
        // One entry per binding.
        let mut depth = vec![0f32; cfg.bindings.len()];
        let mut tracker = Tracker::new(depth.len());
        let mut stream = Stream::new(ids(&cfg), last);
        let mut next_poll = last;
        let mut next_retry = last;
        loop {
            if let Some(end) = self.interrupted() {
                return Ok(Err(end));
            }
            let newer = {
                let shared = lock(&self.shared.config);
                (shared.0 != version).then(|| shared.clone())
            };
            if let Some((v, new)) = newer {
                if new.bindings != cfg.bindings {
                    depth = vec![0.0; new.bindings.len()];
                    tracker = Tracker::new(depth.len());
                    stream = Stream::new(ids(&new), Instant::now());
                }
                (version, cfg) = (v, new);
                self.platform.take_keys(&scans(&cfg), cfg.block_keys)?;
            }
            // `sleep` keeps its 1 ms precision when a game covers this window;
            // waiting on the channel may not.
            sleep(Duration::from_millis(1));
            let mut lost = false;
            if let Some(k) = &link {
                if !poll.is_empty() && Instant::now() >= next_poll {
                    lost = k.send(&poll).is_err();
                    next_poll = Instant::now() + Duration::from_millis(cfg.poll_ms);
                }
                // Take everything queued, so the stick never lags the keys.
                for _ in 0..1000 {
                    match k.recv(Duration::ZERO) {
                        Ok(f) => {
                            let Some((key, d)) = key_depth(&f) else { continue };
                            let now = Instant::now();
                            // Other keys are none of our business, so they are
                            // not recorded either.
                            if let Some(i) = cfg.bindings.iter().position(|b| b.key == key) {
                                recent.push(format!("KEY {key:02X} {d:.3}"));
                                tracker.report(i, d, now);
                                stream.report(i, d, now);
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => {
                            lost = true;
                            break;
                        }
                    }
                }
            }
            let now = Instant::now();
            if lost {
                link = None;
                tracker = Tracker::new(cfg.bindings.len());
                stream = Stream::new(ids(&cfg), now);
                next_retry = now + Duration::from_secs(1);
            } else if link.is_none() && !digital && now >= next_retry {
                link = self.connect(&cfg).ok();
                next_retry = now + Duration::from_secs(1);
            }
            let mut down: Vec<bool> = cfg.bindings.iter().map(|b| self.platform.down(b.scan)).collect();
            if digital {
                // Glide to full over 80 ms, so taps give small movements.
                let step = (now - last).as_secs_f32() / 0.08;
                for (d, on) in depth.iter_mut().zip(&down) {
                    *d = (*d + if *on { step } else { -step }).clamp(0.0, 1.0);
                }
            } else if let Some(k) = &link {
                if let Some(c) = stream.next(&down, now) {
                    recent.push(format!("ASK {:02X}", c[5]));
                    // A dead link shows up as a disconnect on the next read.
                    let _ = k.send(&[c]);
                }
                recent.keys(&cfg.bindings, &down);
                for (d, a) in down.iter_mut().zip(stream.active()) {
                    *d |= a;
                }
                depth = tracker.depths(&down, now);
            } else {
                depth.fill(0.0);
            }
            last = now;
            let paused = self.platform.paused();
            let mut by_action = [0.0; ACTIONS];
            for (b, d) in cfg.bindings.iter().zip(&depth) {
                by_action[b.action as usize] = *d;
            }
            // A real controller keeps working while the keys are paused.
            let keys = if paused { Output::default() } else { cfg.stick.output(&by_action) };
            let info = pad.set(keys, cfg.combine)?;
            self.update(|s| {
                (s.depth, s.pad, s.paused) = (by_action, info, paused);
                s.keyboard = digital || link.is_some();
                s.silent = !digital && link.is_some() && tracker.silent(now);
            });
        }
    }

    fn bind(&self, action: Action) -> Job<String> {
        const NO_DEPTH: &str = "The keyboard sent no depth for that key. Close Gear Link, use the USB cable, and try again.";
        let link = self.connect(&self.config())?;
        self.platform.catch_key()?;
        let end = Instant::now() + self.timing.bind;
        // The key the keyboard is reporting, and the one Windows saw.
        let mut reported = None;
        let mut caught: Option<(u16, Instant)> = None;
        loop {
            if let Some(end) = self.interrupted() {
                return Ok(Err(end));
            }
            let now = Instant::now();
            if now >= end {
                if caught.is_some() {
                    bail!(NO_DEPTH);
                }
                return Ok(Err(End::Stopped));
            }
            self.update(|s| s.phase = Phase::Binding { action, left: (end - now).as_secs_f32() });
            match link.recv(Duration::from_millis(5)) {
                Ok(f) => {
                    if let Some((key, depth)) = key_depth(&f).filter(|k| k.1 > 0.0) {
                        reported = Some((key, depth, now));
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => bail!("The keyboard disconnected."),
            }
            if caught.is_none() {
                caught = self.platform.caught_key().map(|scan| (scan, now));
                if caught.is_some_and(|c| c.0 == 0x01) {
                    return Ok(Err(End::Stopped)); // Esc
                }
            }
            let Some((scan, pressed)) = caught else { continue };
            if now - pressed > Duration::from_secs(1) {
                bail!(NO_DEPTH);
            }
            // A moment later the newest report is about the key just pressed,
            // not about one released right before it.
            let Some((key, _, seen)) = reported else { continue };
            if now - pressed < Duration::from_millis(40) || seen < pressed {
                continue;
            }
            let name = self.platform.key_name(scan);
            let (cfg, before) = {
                let mut c = lock(&self.shared.config);
                c.0 += 1;
                let new = Binding { action, key, scan, name: name.clone() };
                let before = bind(&mut c.1.bindings, new);
                (c.1.clone(), before)
            };
            cfg.save(&self.shared.path)?;
            let moved = before.map_or(String::new(), |b| format!(" It no longer does {}.", b.name()));
            return Ok(Ok(format!("{name} is now {}.{moved}", action.name())));
        }
    }

    fn capture(&self) -> Job<String> {
        let link = self.connect(&self.config())?;
        let start = Instant::now();
        let mut lines = Vec::new();
        while start.elapsed() < self.timing.capture {
            if let Some(end) = self.interrupted() {
                return Ok(Err(end));
            }
            let left = self.timing.capture.saturating_sub(start.elapsed()).as_secs_f32();
            self.update(|s| (s.phase, s.reports) = (Phase::Capturing { left }, lines.len()));
            match link.recv(Duration::from_millis(5)) {
                Ok(f) => {
                    let hex: Vec<String> = f.data.iter().map(|b| format!("{b:02X}")).collect();
                    let t = start.elapsed().as_secs_f32();
                    lines.push(format!("{t:.4} {:04X}:{:04X} {}", f.usage_page, f.usage, hex.join(" ")));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => bail!("The keyboard disconnected."),
            }
        }
        std::fs::create_dir_all(self.dir())?;
        std::fs::write(self.dir().join("capture-raw.txt"), lines.join("\n"))?;
        Ok(Ok(format!("Saved {} reports to capture-raw.txt.", lines.len())))
    }
}

/// The last 30 seconds of an analog session: what the keyboard said about the
/// bound keys, and nothing about any other key. Saved on Stop so problems can
/// be looked into afterwards.
struct Recent {
    start: Instant,
    lines: VecDeque<(f32, String)>,
    down: Vec<bool>,
}

impl Recent {
    fn new() -> Self {
        Self { start: Instant::now(), lines: VecDeque::new(), down: vec![] }
    }

    fn push(&mut self, line: String) {
        let now = self.start.elapsed().as_secs_f32();
        self.lines.push_back((now, line));
        while self.lines.front().is_some_and(|(t, _)| now - t > 30.0) || self.lines.len() > 50_000 {
            self.lines.pop_front();
        }
    }

    fn keys(&mut self, bindings: &[Binding], down: &[bool]) {
        if self.down != down {
            self.down = down.to_vec();
            let held: Vec<_> = bindings.iter().zip(down).filter(|b| *b.1).map(|b| format!("{:02X}", b.0.key)).collect();
            self.push(format!("DOWN [{}]", held.join(" ")));
        }
    }

    fn write(&self, path: &Path) -> Result<()> {
        let mut out = BufWriter::new(std::fs::File::create(path)?);
        for (t, line) in &self.lines {
            writeln!(out, "{t:.4} {line}")?;
        }
        Ok(out.flush()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::Sim;

    fn wait(what: &str, mut ok: impl FnMut() -> bool) {
        let start = Instant::now();
        while !ok() {
            assert!(start.elapsed() < Duration::from_secs(20), "timed out: {what}");
            sleep(Duration::from_millis(5));
        }
    }

    const W: usize = 0;
    const A: usize = 1;
    const D: usize = 3;
    const SPACE: usize = 4;

    fn start(name: &str) -> (Sim, Handle, PathBuf) {
        let dir = std::env::temp_dir().join(format!("azoth-pad-{name}-{}", std::process::id()));
        let sim = Sim::default();
        let ms = Duration::from_millis;
        let timing = Timing { bind: ms(3000), capture: ms(100) };
        (sim.clone(), Handle::spawn(sim, dir.join("azoth-pad.toml"), timing), dir)
    }

    #[test]
    fn several_keys_at_different_depths() {
        let (sim, h, dir) = start("keys");
        let near = |want: &[(Action, f32)]| {
            let mut all = [0.0; ACTIONS];
            want.iter().for_each(|(a, d)| all[*a as usize] = *d);
            let got = h.status().depth;
            (0..ACTIONS).all(|i| (got[i] - all[i]).abs() < 0.03)
        };
        use Action::*;
        h.send(Command::Start { digital: false });
        wait("running", || h.status().phase == Phase::Running);
        sim.hold(&[(W, 0.8)]);
        wait("one key", || near(&[(LeftUp, 0.8)]));
        // Touched too lightly for Windows to notice.
        sim.hold(&[(W, 0.8), (D, 0.15)]);
        wait("light second key", || near(&[(LeftUp, 0.8), (LeftRight, 0.15)]));
        sim.hold(&[(W, 0.9), (D, 0.5)]);
        wait("two keys", || near(&[(LeftUp, 0.9), (LeftRight, 0.5)]));
        for _ in 0..200 {
            assert!(near(&[(LeftUp, 0.9), (LeftRight, 0.5)]), "unsteady: {:?}", h.status().depth);
            sleep(Duration::from_millis(2));
        }
        // Easing off so far that Windows already thinks W is up.
        sim.hold(&[(W, 0.2), (D, 0.7)]);
        wait("both follow", || near(&[(LeftUp, 0.2), (LeftRight, 0.7)]));
        sim.hold(&[(W, 0.6), (A, 0.8), (D, 0.7)]);
        wait("three keys", || near(&[(LeftUp, 0.6), (LeftLeft, 0.8), (LeftRight, 0.7)]));
        sim.unplug(true);
        wait("centred after unplugging", || !h.status().keyboard && sim.pad() == Output::default());
        sim.unplug(false);
        wait("reconnected", || h.status().keyboard && sim.pad() != Output::default());
        sim.hold(&[]);
        wait("all released", || sim.pad() == Output::default());
        h.send(Command::Stop);
        wait("stopped", || h.status().phase == Phase::Idle);
        std::fs::remove_dir_all(dir).unwrap_or_default();
    }

    #[test]
    fn binding_keys_and_combining() {
        let (sim, h, dir) = start("bind");
        let bind = |action, key: usize| {
            h.send(Command::Bind(action));
            wait("asking", || matches!(h.status().phase, Phase::Binding { .. }));
            sim.hold(&[(key, 0.9)]);
            wait("bound", || h.status().phase == Phase::Idle);
            sim.hold(&[]);
            h.status().note
        };
        let note = bind(Action::RightTrigger, SPACE);
        assert_eq!(note, Some(Note::Info("Space is now right trigger.".into())));
        let note = bind(Action::RightUp, W);
        assert_eq!(note, Some(Note::Info("W is now right stick up. It no longer does left stick up.".into())));
        assert_eq!(Config::load(&dir.join("azoth-pad.toml")).unwrap(), h.config());

        // Esc leaves everything as it was.
        let before = h.config();
        h.send(Command::Bind(Action::LeftUp));
        wait("asking", || matches!(h.status().phase, Phase::Binding { .. }));
        sim.escape();
        wait("cancelled", || h.status().phase == Phase::Idle);
        assert_eq!(h.config(), before);

        h.send(Command::Start { digital: false });
        sim.hold(&[(SPACE, 0.5), (W, 1.0)]);
        wait("trigger and right stick", || {
            let o = sim.pad();
            (o.triggers.1 - 0.5).abs() < 0.03 && o.right.1 > 0.99 && o.left == (0.0, 0.0)
        });
        // The real controller joins in, without a restart.
        sim.real(Output { left: (0.0, 1.0), ..Output::default() });
        assert_eq!(sim.pad().left, (0.0, 0.0));
        h.edit(|c| c.combine = true);
        wait("combined", || sim.pad().left == (0.0, 1.0) && sim.pad().right.1 > 0.99);
        h.send(Command::Stop);
        wait("stopped", || h.status().phase == Phase::Idle);

        // Only bound keys are ever written to disk.
        let log = std::fs::read_to_string(dir.join("capture-run.txt")).unwrap();
        assert!(log.contains("KEY 12") && !log.contains("KEY 21 "));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn on_off_keys() {
        let (sim, h, dir) = start("digital");
        h.send(Command::Start { digital: true });
        sim.hold(&[(A, 0.5)]);
        wait("full tilt", || sim.pad().left == (-1.0, 0.0));
        h.send(Command::Stop);
        wait("stopped", || h.status().phase == Phase::Idle);
        std::fs::remove_dir_all(dir).unwrap_or_default();
    }
}
