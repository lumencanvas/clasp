//! MELSEC devices, and addresses as GX Works writes them (`D100`, `M0`,
//! `X1F`, `D100.F`).

use std::fmt;

/// Which CPUs a client talks to: it decides how X and Y are numbered and
/// whether the iQ-R form of device access (four-byte device numbers,
/// two-byte device codes) is used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Series {
    /// Q, L, QnA and the iQ-R or iQ-F in their Q-compatible mode: what
    /// most PLCs and Ethernet modules take.
    #[default]
    Q,
    /// iQ-R and iQ-L with their own device access, needed for `RD` and for
    /// device numbers past 16,777,215.
    IqR,
    /// iQ-F (FX5): as Q, but X and Y are numbered in octal, as GX Works3
    /// shows them on an FX5.
    IqF,
}

impl Series {
    /// `q`, `l`, `iqr`, `iq-r`, `iql`, `iqf`, `iq-f`, `fx5`.
    pub fn parse(text: &str) -> Result<Series, String> {
        let t = text
            .trim()
            .to_ascii_lowercase()
            .replace(['-', ' ', '_'], "");
        Ok(match t.as_str() {
            "q" | "l" | "qna" | "qnu" => Series::Q,
            "iqr" | "iql" | "r" => Series::IqR,
            "iqf" | "fx5" | "fx5u" | "fx5uc" | "fx5uj" => Series::IqF,
            _ => return Err(format!("series {text:?} is not one of q, iqr or iqf")),
        })
    }

    /// Whether requests use the iQ-R form of device access.
    pub fn extended(self) -> bool {
        self == Series::IqR
    }
}

/// How a device's numbers are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notation {
    Decimal,
    Hex,
    Octal,
}

impl Notation {
    pub fn radix(self) -> u32 {
        match self {
            Notation::Decimal => 10,
            Notation::Hex => 16,
            Notation::Octal => 8,
        }
    }
}

macro_rules! devices {
    ($( $name:ident = $code:literal, $bit:literal, $hex:literal, $ascii:literal, $doc:literal; )*) => {
        /// A MELSEC device: a kind of bit or word memory in the CPU.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[allow(clippy::upper_case_acronyms)]
        pub enum Device {
            $( #[doc = $doc] $name, )*
        }

        impl Device {
            /// Every device this crate knows.
            pub const ALL: &'static [Device] = &[$( Device::$name, )*];

            /// Its device code in binary requests.
            pub fn code(self) -> u16 {
                match self { $( Device::$name => $code, )* }
            }

            /// Whether each of its points is one bit (otherwise one word).
            pub fn is_bit(self) -> bool {
                match self { $( Device::$name => $bit, )* }
            }

            /// Its name, as GX Works writes it.
            pub fn name(self) -> &'static str {
                match self { $( Device::$name => stringify!($name), )* }
            }

            /// What it is, in words.
            pub fn describe(self) -> &'static str {
                match self { $( Device::$name => $doc, )* }
            }

            /// Its device code in Q-form ASCII requests: two characters.
            fn ascii_q(self) -> &'static str {
                match self { $( Device::$name => $ascii, )* }
            }

            fn hex(self) -> bool {
                match self { $( Device::$name => $hex, )* }
            }
        }
    };
}

devices! {
    SM = 0x91, true, false, "SM", "special relays";
    SD = 0xA9, false, false, "SD", "special registers";
    X = 0x9C, true, true, "X*", "inputs";
    Y = 0x9D, true, true, "Y*", "outputs";
    M = 0x90, true, false, "M*", "internal relays";
    L = 0x92, true, false, "L*", "latch relays";
    F = 0x93, true, false, "F*", "annunciators";
    V = 0x94, true, false, "V*", "edge relays";
    B = 0xA0, true, true, "B*", "link relays";
    S = 0x98, true, false, "S*", "step relays";
    D = 0xA8, false, false, "D*", "data registers";
    W = 0xB4, false, true, "W*", "link registers";
    TS = 0xC1, true, false, "TS", "timer contacts";
    TC = 0xC0, true, false, "TC", "timer coils";
    TN = 0xC2, false, false, "TN", "timer current values";
    STS = 0xC7, true, false, "SS", "retentive timer contacts";
    STC = 0xC6, true, false, "SC", "retentive timer coils";
    STN = 0xC8, false, false, "SN", "retentive timer current values";
    CS = 0xC4, true, false, "CS", "counter contacts";
    CC = 0xC3, true, false, "CC", "counter coils";
    CN = 0xC5, false, false, "CN", "counter current values";
    SB = 0xA1, true, true, "SB", "link special relays";
    SW = 0xB5, false, true, "SW", "link special registers";
    DX = 0xA2, true, true, "DX", "direct inputs";
    DY = 0xA3, true, true, "DY", "direct outputs";
    Z = 0xCC, false, false, "Z*", "index registers";
    R = 0xAF, false, false, "R*", "file registers";
    ZR = 0xB0, false, false, "ZR", "file registers (serial numbers)";
    RD = 0x2C, false, false, "RD", "refresh data registers (iQ-R)";
}

impl Device {
    /// How its numbers are written on `series`.
    pub fn notation(self, series: Series) -> Notation {
        if series == Series::IqF && matches!(self, Device::X | Device::Y) {
            Notation::Octal
        } else if self.hex() {
            Notation::Hex
        } else {
            Notation::Decimal
        }
    }

    /// Whether only the iQ-R form of device access reaches it.
    pub fn needs_extended(self) -> bool {
        self == Device::RD
    }

    /// Its device code in ASCII requests: two characters in the Q form,
    /// four in the iQ-R form.
    pub fn ascii_code(self, extended: bool) -> String {
        if extended {
            format!("{:*<4}", self.name())
        } else {
            self.ascii_q().to_string()
        }
    }

    /// The device whose name is `name` (case ignored).
    pub fn named(name: &str) -> Option<Device> {
        Device::ALL
            .iter()
            .copied()
            .find(|d| d.name().eq_ignore_ascii_case(name))
    }

    /// The device whose binary code is `code`.
    pub fn from_code(code: u16) -> Option<Device> {
        Device::ALL.iter().copied().find(|d| d.code() == code)
    }

    /// The device whose ASCII code is `text`, in either form.
    pub fn from_ascii(text: &str) -> Option<Device> {
        Device::ALL
            .iter()
            .copied()
            .find(|d| d.ascii_q() == text || d.ascii_code(true) == text)
    }

    /// `number` as GX Works writes it for this device.
    pub fn format_number(self, number: u32, series: Series) -> String {
        match self.notation(series) {
            Notation::Decimal => number.to_string(),
            Notation::Hex => format!("{number:X}"),
            Notation::Octal => format!("{number:o}"),
        }
    }
}

impl fmt::Display for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The largest device number the Q form of device access carries.
pub const MAX_Q_NUMBER: u32 = 0xFF_FFFF;

/// Where a value is: a device, a point number, and for a bit of a word
/// device the bit (0 to 15).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Address {
    pub device: Device,
    pub number: u32,
    pub bit: Option<u8>,
}

impl Address {
    /// Read an address as GX Works writes it: `D100`, `M0`, `X1F`, `ZR1000`,
    /// and a bit of a word as `D100.F` (the bit in hex, 0 to F). X and Y are
    /// octal on an iQ-F, so `series` says how to read their numbers.
    pub fn parse(text: &str, series: Series) -> Result<Address, String> {
        let text = text.trim();
        let (word, bit) = match text.split_once('.') {
            Some((word, bit)) => {
                let n = u8::from_str_radix(bit, 16)
                    .ok()
                    .filter(|n| *n < 16 && bit.len() == 1)
                    .ok_or_else(|| format!("{text}: a bit of a word is 0 to F, such as D100.F"))?;
                (word, Some(n))
            }
            None => (text, None),
        };
        // A hex device's number may start with a letter (XA0, BF): take
        // the longest device name that leaves a number.
        let (device, digits) = match longest_device(word) {
            Some(found) => found,
            None => {
                let split = word
                    .find(|c: char| c.is_ascii_digit())
                    .ok_or_else(|| format!("{text}: give a device and a number, such as D100"))?;
                let (name, digits) = word.split_at(split);
                let device = Device::named(name)
                    .ok_or_else(|| format!("{text}: {name:?} is not a MELSEC device"))?;
                (device, digits)
            }
        };
        let notation = device.notation(series);
        let number = u32::from_str_radix(digits, notation.radix()).map_err(|_| {
            let kind = match notation {
                Notation::Decimal => "decimal",
                Notation::Hex => "hexadecimal",
                Notation::Octal => "octal",
            };
            format!("{text}: {device} is numbered in {kind}")
        })?;
        if bit.is_some() && device.is_bit() {
            return Err(format!(
                "{text}: {device} is a bit device; a bit number goes on a word, such as D100.F"
            ));
        }
        if device.needs_extended() && series != Series::IqR {
            return Err(format!("{text}: {device} is read with series iqr"));
        }
        if number > MAX_Q_NUMBER && series != Series::IqR {
            return Err(format!(
                "{text}: past {MAX_Q_NUMBER}, a device number needs series iqr"
            ));
        }
        Ok(Address {
            device,
            number,
            bit,
        })
    }

    /// The address as GX Works writes it on `series`.
    pub fn to_string_for(&self, series: Series) -> String {
        let mut s = format!(
            "{}{}",
            self.device,
            self.device.format_number(self.number, series)
        );
        if let Some(bit) = self.bit {
            s.push_str(&format!(".{bit:X}"));
        }
        s
    }
}

/// The device a hex-numbered address names, when its number starts with a
/// letter: `XA0` is X, `DXA` is DX, `BF` is B.
fn longest_device(word: &str) -> Option<(Device, &str)> {
    let upper = word.to_ascii_uppercase();
    let mut best: Option<(Device, usize)> = None;
    for device in Device::ALL {
        let name = device.name();
        if !upper.starts_with(name) || !device.hex() {
            continue;
        }
        let rest = &word[name.len()..];
        if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        if best.is_none_or(|(_, len)| name.len() > len) {
            best = Some((*device, name.len()));
        }
    }
    let (device, len) = best?;
    // A decimal device whose name is longer wins: `SD10` is SD, not S.
    let decimal = Device::ALL.iter().find(|d| {
        !d.hex()
            && d.name().len() > len
            && upper.starts_with(d.name())
            && word[d.name().len()..].chars().all(|c| c.is_ascii_digit())
            && word.len() > d.name().len()
    });
    if decimal.is_some() {
        return None;
    }
    Some((device, &word[len..]))
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_string_for(Series::Q))
    }
}

#[cfg(test)]
#[path = "device_tests.rs"]
mod tests;
