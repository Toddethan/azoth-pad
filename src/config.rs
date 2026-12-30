use crate::{decode::{Rule, KEYS}, stick::StickConfig};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// A command as raw bytes, report ID first.
pub type Command = Vec<u8>;

/// First command bytes this program refuses to send. Per the public notes on
/// this keyboard's firmware they enter the bootloader (7B), reboot (B0), write
/// arbitrary memory (C0, FB), unlock other commands (FA) or switch modes (FD).
const REFUSED: [u8; 6] = [0x7B, 0xB0, 0xC0, 0xFA, 0xFB, 0xFD];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// USB product IDs to look for (vendor is always ASUS, 0B05).
    pub pids: Vec<u16>,
    /// Hide W/A/S/D key presses from other programs while the stick is on.
    pub block_keys: bool,
    /// Commands sent once after connecting, as hex, report ID first.
    pub init: Vec<String>,
    /// Commands sent every `poll_ms`, for firmware that must be asked.
    pub poll: Vec<String>,
    pub poll_ms: u64,
    /// Usage page of the collection that commands are written to.
    pub command_usage_page: u16,
    pub stick: StickConfig,
    /// Written by key setup.
    pub keys: Vec<Rule>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pids: vec![0x1C10, 0x1AD0],
            block_keys: true,
            init: vec![],
            poll: vec![],
            poll_ms: 4,
            command_usage_page: 0xFF00,
            stick: StickConfig::default(),
            keys: vec![],
        }
    }
}

impl Config {
    /// Read the file, or use defaults if there is none yet.
    pub fn load(path: &Path) -> Result<Self> {
        let cfg: Self = match std::fs::read_to_string(path) {
            Ok(text) => {
                toml::from_str(&text).with_context(|| format!("reading {}", path.display()))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        cfg.stick.validate().map_err(anyhow::Error::msg)?;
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

    /// Whether all four stick keys have been set up.
    pub fn ready(&self) -> bool {
        KEYS.iter().all(|k| self.keys.iter().any(|r| r.key == *k))
    }

    /// The decoded (init, poll) commands.
    pub fn commands(&self) -> Result<(Vec<Command>, Vec<Command>)> {
        let all = |list: &[String]| list.iter().map(|s| parse_command(s)).collect::<Result<Vec<_>>>();
        Ok((all(&self.init)?, all(&self.poll)?))
    }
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
    use crate::decode::Kind;

    #[test]
    fn round_trip() {
        let cfg = Config {
            init: vec!["00 25 01".into()],
            keys: vec![Rule {
                key: 'W', usage_page: 0xFF00, usage: 1, len: 64,
                header: vec![(0, 0xA0), (3, 0x1A)],
                offset: 4, kind: Kind::U16le, rest: 0, full: 350,
            }],
            ..Config::default()
        };
        assert_eq!(toml::from_str::<Config>(&toml::to_string(&cfg).unwrap()).unwrap(), cfg);
    }

    #[test]
    fn dangerous_or_malformed_commands_are_refused() {
        assert_eq!(parse_command("00 25 0a").unwrap(), [0, 0x25, 0x0A]);
        for bad in ["00 7B AA 41 53 55 53 AA", "00 C0 83", "00 b0", "zz 01", "25", ""] {
            assert!(parse_command(bad).is_err(), "{bad}");
        }
    }
}
