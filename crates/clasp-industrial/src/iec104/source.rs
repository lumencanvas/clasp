//! An IEC 104 point's source: `[station/]ioa`, and for a point that is
//! written the command it sends, `5001 single`, `5001 single sbo`.

use iec60870::station::CommandKind;
use iec60870::{CommonAddress, Ioa};
use std::fmt;

/// Where a point is, and what a write of it sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    /// The station (common address); the gateway's when not given.
    pub station: Option<u16>,
    pub ioa: u32,
    pub command: Option<CommandKind>,
    /// Select before operate: the station is asked to select the
    /// command first, and executes it only after.
    pub sbo: bool,
}

impl Source {
    pub fn parse(text: &str) -> Result<Source, String> {
        let mut words = text.split_whitespace();
        let at = words
            .next()
            .ok_or("give the information object address, such as 4001 or 2/4001")?;
        let (station, ioa) = match at.split_once('/') {
            Some((ca, ioa)) => (Some(number(ca, "station", 0xFFFF)? as u16), ioa),
            None => (None, at),
        };
        let ioa = number(ioa, "information object address", 0xFF_FFFF)?;
        let mut source = Source {
            station,
            ioa,
            command: None,
            sbo: false,
        };
        for word in words {
            match word.to_ascii_lowercase().as_str() {
                "sbo" | "select" => source.sbo = true,
                kind => {
                    if source.command.is_some() {
                        return Err(format!("{word:?}: one command kind only"));
                    }
                    source.command = Some(command(kind)?);
                }
            }
        }
        if source.sbo && source.command.is_none() {
            return Err("sbo needs the command, such as 5001 single sbo".into());
        }
        Ok(source)
    }

    pub fn station(&self, default: u16) -> CommonAddress {
        CommonAddress(self.station.unwrap_or(default))
    }

    pub fn ioa(&self) -> Ioa {
        Ioa(self.ioa)
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(ca) = self.station {
            write!(f, "{ca}/")?;
        }
        write!(f, "{}", self.ioa)?;
        if let Some(kind) = self.command {
            write!(f, " {}", name(kind))?;
        }
        if self.sbo {
            f.write_str(" sbo")?;
        }
        Ok(())
    }
}

fn number(text: &str, what: &str, max: u32) -> Result<u32, String> {
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|n| *n <= max)
        .ok_or_else(|| format!("{text:?}: a {what} is a number up to {max}"))
}

/// A command kind by its name, or its IEC type name.
fn command(text: &str) -> Result<CommandKind, String> {
    Ok(match text {
        "single" | "c_sc_na_1" | "c_sc_ta_1" => CommandKind::Single,
        "double" | "c_dc_na_1" | "c_dc_ta_1" => CommandKind::Double,
        "step" | "c_rc_na_1" | "c_rc_ta_1" => CommandKind::Step,
        "normalized" | "c_se_na_1" | "c_se_ta_1" => CommandKind::Normalized,
        "scaled" | "c_se_nb_1" | "c_se_tb_1" => CommandKind::Scaled,
        "float" | "c_se_nc_1" | "c_se_tc_1" => CommandKind::Float,
        "bits" | "bitstring" | "c_bo_na_1" | "c_bo_ta_1" => CommandKind::Bitstring,
        other => {
            return Err(format!(
            "{other:?} is not a command: single, double, step, normalized, scaled, float or bits"
        ))
        }
    })
}

pub fn name(kind: CommandKind) -> &'static str {
    match kind {
        CommandKind::Single => "single",
        CommandKind::Double => "double",
        CommandKind::Step => "step",
        CommandKind::Normalized => "normalized",
        CommandKind::Scaled => "scaled",
        CommandKind::Float => "float",
        CommandKind::Bitstring => "bits",
    }
}
