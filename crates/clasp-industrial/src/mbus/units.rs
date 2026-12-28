//! Units: every meter's energy in kWh, its volume in m³, and so on, so
//! two meters that count in different units read alike. A point that
//! names another unit of the same quantity (MWh, GJ, l, l/h) is converted
//! to it.

/// A quantity the gateway converts, and the unit it publishes by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dim {
    Energy,
    Volume,
    Mass,
    Power,
    VolumeFlow,
    MassFlow,
    Temperature,
    TemperatureDifference,
    Pressure,
    /// A duration published in hours (operating time).
    Hours,
    /// A duration published in seconds (averaging duration).
    Seconds,
    Voltage,
    Current,
    Frequency,
    ReactiveEnergy,
    ApparentEnergy,
    ReactivePower,
    ApparentPower,
    Percent,
}

impl Dim {
    /// The unit published when the point names none.
    pub fn unit(self) -> &'static str {
        match self {
            Dim::Energy => "kWh",
            Dim::Volume => "m³",
            Dim::Mass => "kg",
            Dim::Power => "kW",
            Dim::VolumeFlow => "m³/h",
            Dim::MassFlow => "kg/h",
            Dim::Temperature => "°C",
            Dim::TemperatureDifference => "K",
            Dim::Pressure => "bar",
            Dim::Hours => "h",
            Dim::Seconds => "s",
            Dim::Voltage => "V",
            Dim::Current => "A",
            Dim::Frequency => "Hz",
            Dim::ReactiveEnergy => "kvarh",
            Dim::ApparentEnergy => "kVAh",
            Dim::ReactivePower => "kvar",
            Dim::ApparentPower => "kVA",
            Dim::Percent => "%",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Dim::Energy => "energy",
            Dim::Volume => "volume",
            Dim::Mass => "mass",
            Dim::Power => "power",
            Dim::VolumeFlow => "volume flow",
            Dim::MassFlow => "mass flow",
            Dim::Temperature => "temperature",
            Dim::TemperatureDifference => "temperature difference",
            Dim::Pressure => "pressure",
            Dim::Hours | Dim::Seconds => "duration",
            Dim::Voltage => "voltage",
            Dim::Current => "current",
            Dim::Frequency => "frequency",
            Dim::ReactiveEnergy => "reactive energy",
            Dim::ApparentEnergy => "apparent energy",
            Dim::ReactivePower => "reactive power",
            Dim::ApparentPower => "apparent power",
            Dim::Percent => "relative humidity",
        }
    }

    /// The units of this quantity, by symbol: a value `v` in one is
    /// `v × factor + offset` in a common unit, the same for every unit of
    /// one quantity, so two convert through it.
    fn units(self) -> &'static [(&'static str, f64, f64)] {
        const CAL: f64 = 4.1868 / 3.6e6;
        const GAL: f64 = 0.003_785_411_784;
        match self {
            Dim::Energy => &[
                ("Wh", 1e-3, 0.0),
                ("kWh", 1.0, 0.0),
                ("MWh", 1e3, 0.0),
                ("GWh", 1e6, 0.0),
                ("J", 1.0 / 3.6e6, 0.0),
                ("kJ", 1.0 / 3.6e3, 0.0),
                ("MJ", 1.0 / 3.6, 0.0),
                ("GJ", 1e3 / 3.6, 0.0),
                ("cal", CAL, 0.0),
                ("kcal", CAL * 1e3, 0.0),
                ("Mcal", CAL * 1e6, 0.0),
                ("Gcal", CAL * 1e9, 0.0),
            ],
            Dim::Volume => &[
                ("m³", 1.0, 0.0),
                ("m3", 1.0, 0.0),
                ("l", 1e-3, 0.0),
                ("L", 1e-3, 0.0),
                ("ft³", 0.028_316_846_592, 0.0),
                ("ft3", 0.028_316_846_592, 0.0),
                ("US gal", GAL, 0.0),
                ("gal", GAL, 0.0),
            ],
            Dim::Mass => &[("kg", 1.0, 0.0), ("t", 1e3, 0.0), ("g", 1e-3, 0.0)],
            Dim::Power => &[
                ("W", 1e-3, 0.0),
                ("kW", 1.0, 0.0),
                ("MW", 1e3, 0.0),
                ("J/h", 1.0 / 3.6e6, 0.0),
                ("kJ/h", 1.0 / 3.6e3, 0.0),
                ("MJ/h", 1.0 / 3.6, 0.0),
                ("GJ/h", 1e3 / 3.6, 0.0),
            ],
            Dim::VolumeFlow => &[
                ("m³/h", 1.0, 0.0),
                ("m3/h", 1.0, 0.0),
                ("m³/min", 60.0, 0.0),
                ("m3/min", 60.0, 0.0),
                ("m³/s", 3600.0, 0.0),
                ("m3/s", 3600.0, 0.0),
                ("l/h", 1e-3, 0.0),
                ("l/min", 0.06, 0.0),
                ("l/s", 3.6, 0.0),
                ("US gal/min", GAL * 60.0, 0.0),
                ("gal/min", GAL * 60.0, 0.0),
                ("US gal/h", GAL, 0.0),
                ("gal/h", GAL, 0.0),
            ],
            Dim::MassFlow => &[("kg/h", 1.0, 0.0), ("kg/s", 3600.0, 0.0), ("t/h", 1e3, 0.0)],
            Dim::Temperature => &[
                ("°C", 1.0, 0.0),
                ("degC", 1.0, 0.0),
                ("C", 1.0, 0.0),
                ("K", 1.0, -273.15),
                ("°F", 5.0 / 9.0, -160.0 / 9.0),
                ("degF", 5.0 / 9.0, -160.0 / 9.0),
                ("F", 5.0 / 9.0, -160.0 / 9.0),
            ],
            Dim::TemperatureDifference => &[
                ("K", 1.0, 0.0),
                ("°C", 1.0, 0.0),
                ("degC", 1.0, 0.0),
                ("°F", 5.0 / 9.0, 0.0),
                ("degF", 5.0 / 9.0, 0.0),
            ],
            Dim::Pressure => &[
                ("bar", 1.0, 0.0),
                ("mbar", 1e-3, 0.0),
                ("Pa", 1e-5, 0.0),
                ("kPa", 1e-2, 0.0),
                ("MPa", 10.0, 0.0),
                ("psi", 0.068_947_572_93, 0.0),
            ],
            Dim::Hours | Dim::Seconds => &[
                ("s", 1.0, 0.0),
                ("min", 60.0, 0.0),
                ("h", 3600.0, 0.0),
                ("d", 86_400.0, 0.0),
            ],
            Dim::Voltage => &[("V", 1.0, 0.0), ("mV", 1e-3, 0.0), ("kV", 1e3, 0.0)],
            Dim::Current => &[("A", 1.0, 0.0), ("mA", 1e-3, 0.0)],
            Dim::Frequency => &[("Hz", 1.0, 0.0)],
            Dim::ReactiveEnergy => &[
                ("varh", 1e-3, 0.0),
                ("kvarh", 1.0, 0.0),
                ("Mvarh", 1e3, 0.0),
            ],
            Dim::ApparentEnergy => &[("VAh", 1e-3, 0.0), ("kVAh", 1.0, 0.0), ("MVAh", 1e3, 0.0)],
            Dim::ReactivePower => &[("var", 1e-3, 0.0), ("kvar", 1.0, 0.0), ("Mvar", 1e3, 0.0)],
            Dim::ApparentPower => &[("VA", 1e-3, 0.0), ("kVA", 1.0, 0.0), ("MVA", 1e3, 0.0)],
            Dim::Percent => &[("%", 1.0, 0.0)],
        }
    }

    fn of(self, unit: &str) -> Option<(f64, f64)> {
        let unit = unit.trim();
        self.units()
            .iter()
            .find(|(symbol, _, _)| *symbol == unit)
            .map(|(_, factor, offset)| (*factor, *offset))
    }

    /// Whether `unit` is one of this quantity's.
    pub fn knows(self, unit: &str) -> bool {
        self.of(unit).is_some()
    }

    /// The symbols a point may name, for an error.
    pub fn symbols(self) -> String {
        let mut out: Vec<&str> = Vec::new();
        for (symbol, _, _) in self.units() {
            if !symbol.is_ascii() || !out.iter().any(|s| s.eq_ignore_ascii_case(symbol)) {
                out.push(symbol);
            }
        }
        out.join(", ")
    }

    /// `value` in `from` (the meter's unit), in `to`.
    pub fn convert(self, value: f64, from: &str, to: &str) -> Option<f64> {
        let (f1, o1) = self.of(from)?;
        let (f2, o2) = self.of(to)?;
        Some(tidy((value * f1 + o1 - o2) / f2))
    }
}

/// `v` to 12 significant digits, so a conversion's rounding noise
/// (456798.99999999994 for 456.799 m³ in litres) does not show. A meter
/// counts to 8 or 12 digits.
fn tidy(v: f64) -> f64 {
    if v == 0.0 || !v.is_finite() {
        return v;
    }
    let digits = 11 - v.abs().log10().floor() as i32;
    if digits >= 0 {
        let s = 10f64.powi(digits);
        (v * s).round() / s
    } else {
        let s = 10f64.powi(-digits);
        (v / s).round() * s
    }
}

/// The dimension a unit symbol belongs to, for a record the source does
/// not name by its quantity (`record N`): the quantity's of the record
/// when it has one, else the first that knows the symbol.
pub fn dim_of(unit: &str) -> Option<Dim> {
    const ALL: &[Dim] = &[
        Dim::Energy,
        Dim::Volume,
        Dim::Mass,
        Dim::Power,
        Dim::VolumeFlow,
        Dim::MassFlow,
        Dim::Temperature,
        Dim::Pressure,
        Dim::Seconds,
        Dim::Voltage,
        Dim::Current,
        Dim::Frequency,
        Dim::ReactiveEnergy,
        Dim::ApparentEnergy,
        Dim::ReactivePower,
        Dim::ApparentPower,
        Dim::Percent,
    ];
    ALL.iter().copied().find(|d| d.knows(unit))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Option<f64>, b: f64) -> bool {
        a.is_some_and(|a| (a - b).abs() < 1e-9 * b.abs().max(1.0))
    }

    #[test]
    fn conversions() {
        assert!(close(
            Dim::Energy.convert(12_345_000.0, "Wh", "kWh"),
            12_345.0
        ));
        assert!(close(Dim::Energy.convert(3.6, "GJ", "kWh"), 1000.0));
        assert!(close(Dim::Energy.convert(1.0, "Mcal", "kWh"), 1.163));
        assert!(close(Dim::Energy.convert(1500.0, "kWh", "MWh"), 1.5));
        assert!(close(Dim::Volume.convert(1234.0, "l", "m³"), 1.234));
        assert!(close(Dim::VolumeFlow.convert(0.5, "m³/min", "m3/h"), 30.0));
        assert!(close(Dim::VolumeFlow.convert(1.2, "m³/h", "l/h"), 1200.0));
        assert!(close(Dim::Temperature.convert(300.0, "K", "°C"), 26.85));
        assert!(close(Dim::Temperature.convert(212.0, "°F", "°C"), 100.0));
        assert!(close(
            Dim::TemperatureDifference.convert(9.0, "°F", "K"),
            5.0
        ));
        assert!(close(Dim::Hours.convert(2.0, "d", "h"), 48.0));
        assert!(close(Dim::Seconds.convert(2.0, "min", "s"), 120.0));
        assert!(close(Dim::Power.convert(2500.0, "W", "kW"), 2.5));
        assert_eq!(Dim::Energy.convert(1.0, "m³", "kWh"), None);
        assert!(Dim::Energy.symbols().starts_with("Wh, kWh, MWh"));
        assert_eq!(dim_of("m³/h"), Some(Dim::VolumeFlow));
        assert_eq!(dim_of("kWh"), Some(Dim::Energy));
        assert_eq!(dim_of("furlongs"), None);
    }
}
