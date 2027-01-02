use crate::binding::{wasd, Binding};
use crate::colors::Colors;
use crate::stick::{Response, Responses};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// A command as raw bytes, report ID first.
pub type Command = Vec<u8>;

/// First command bytes this program refuses to send. Per the public notes on
/// this keyboard's firmware they enter the bootloader (7B), reboot (B0), write
/// arbitrary memory (C0, FB), unlock other commands (FA) or switch modes (FD).
const REFUSED: [u8; 6] = [0x7B, 0xB0, 0xC0, 0xFA, 0xFB, 0xFD];

/// Which connection to the keyboard to use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Connect {
    /// The cable if it is plugged in, otherwise the receiver.
    #[default]
    Auto,
    Cable,
    Receiver,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub connect: Connect,
    /// Extra USB product IDs to treat as the keyboard on its cable (vendor is
    /// always ASUS, 0B05).
    pub pids: Vec<u16>,
    /// Hide bound keys from other programs while the controller is on.
    pub block_keys: bool,
    /// Add a real controller's input to the virtual one.
    pub combine: bool,
    /// Commands sent once after connecting, as hex, report ID first.
    pub init: Vec<String>,
    /// Commands sent every `poll_ms`, for firmware that must be asked.
    pub poll: Vec<String>,
    pub poll_ms: u64,
    /// Usage page of the collection that commands are written to.
    pub command_usage_page: u16,
    pub response: Responses,
    pub colors: Colors,
    pub bindings: Vec<Binding>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            connect: Connect::Auto,
            pids: vec![],
            block_keys: true,
            combine: false,
            init: vec![],
            poll: vec![],
            poll_ms: 4,
            command_usage_page: 0xFF00,
            response: Responses::default(),
            colors: Colors::default(),
            bindings: wasd(false),
        }
    }
}

impl Config {
    /// Read the file, or use defaults if there is none yet.
    pub fn load(path: &Path) -> Result<Self> {
        let cfg: Self = match std::fs::read_to_string(path) {
            Ok(text) => parse(&text).with_context(|| format!("reading {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        for r in cfg.response.each() {
            r.validate().map_err(anyhow::Error::msg)?;
        }
        ensure!(cfg.poll_ms > 0, "poll_ms must be at least 1");
        cfg.commands()?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, toml::to_string(self)?)
            .with_context(|| format!("writing {}", path.display()))
    }

    /// The decoded (init, poll) commands.
    pub fn commands(&self) -> Result<(Vec<Command>, Vec<Command>)> {
        let all = |list: &[String]| list.iter().map(|s| parse_command(s)).collect::<Result<Vec<_>>>();
        Ok((all(&self.init)?, all(&self.poll)?))
    }
}

fn parse(text: &str) -> Result<Config> {
    let mut table: toml::Table = text.parse()?;
    // Version 0.4 and older: WASD only, on one stick, learned by watching.
    table.remove("keys");
    let side = table.get_mut("stick").and_then(|s| s.as_table_mut()).and_then(|s| s.remove("side"));
    // Version 0.6 and older: one response for everything, and the receiver's
    // product ID in the same list as the cable's.
    let shared = table.remove("stick").map(|s| s.try_into::<Response>()).transpose()?;
    if shared.is_some() {
        table.remove("pids");
    }
    let mut cfg: Config = table.clone().try_into()?;
    if let Some(r) = shared {
        cfg.response = Responses::all(&r);
    }
    if !table.contains_key("bindings") && side.is_some_and(|s| s.as_str() == Some("right")) {
        cfg.bindings = wasd(true);
    }
    Ok(cfg)
}

pub fn parse_command(text: &str) -> Result<Command> {
    let bytes = text
        .split_whitespace()
        .map(|b| u8::from_str_radix(b, 16))
        .collect::<Result<Vec<u8>, _>>()
        .with_context(|| format!("command {text:?} is not space-separated hex bytes"))?;
    ensure!(bytes.len() >= 2, "command {text:?} needs a report ID and at least one byte");
    if REFUSED.contains(&bytes[1]) {
        bail!("command {text:?} is refused: {:02X} can reboot or damage the keyboard", bytes[1]);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let cfg = Config { init: vec!["00 25 01".into()], bindings: wasd(true), ..Config::default() };
        assert_eq!(parse(&toml::to_string(&cfg).unwrap()).unwrap(), cfg);
        let none = Config { bindings: vec![], ..Config::default() };
        assert_eq!(parse(&toml::to_string(&none).unwrap()).unwrap(), none);
    }

    #[test]
    fn settings_from_older_versions_are_kept() {
        let old = "pids = [7184, 6864]\nblock_keys = false\n[stick]\nside = \"right\"\ndeadzone = 0.0\n[[keys]]\nkey = \"W\"\n";
        let cfg = parse(old).unwrap();
        assert!(!cfg.block_keys && cfg.response.each().iter().all(|r| r.deadzone == 0.0));
        assert_eq!(cfg.bindings, wasd(true));
        assert_eq!(parse("[stick]\nside = \"left\"\n").unwrap().bindings, wasd(false));
    }

    #[test]
    fn dangerous_or_malformed_commands_are_refused() {
        assert_eq!(parse_command("00 25 0a").unwrap(), [0, 0x25, 0x0A]);
        for bad in ["00 7B AA 41 53 55 53 AA", "00 C0 83", "00 b0", "zz 01", "25", ""] {
            assert!(parse_command(bad).is_err(), "{bad}");
        }
    }
}
