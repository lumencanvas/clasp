//! A point's source: an IEC 61850 object reference with its functional
//! constraint, as `IED1LD0/MMXU1.TotW.mag.f[MX]`, or in the MMS form a
//! server lists, `IED1LD0/MMXU1$MX$TotW$mag$f`.

use iec61850_kit::common::{Fc, ObjectReference};

/// Where a point is in the IED.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The logical device, `IED1LD0`.
    pub ld: String,
    /// The logical node, `MMXU1`.
    pub ln: String,
    pub fc: Fc,
    /// Below the logical node: the data object, then any sub objects and
    /// attributes, `["TotW", "mag", "f"]`. An array element is its own
    /// part, `phsAHar(2)`.
    pub path: Vec<String>,
}

impl Source {
    /// Read `text`: a reference with its constraint in brackets, or the
    /// MMS form, which carries it.
    pub fn parse(text: &str) -> Result<Source, String> {
        let text = text.trim();
        let (reference, fc) = match text.strip_suffix(']').and_then(|t| t.rsplit_once('[')) {
            Some((reference, fc)) => {
                let fc = Fc::parse(fc.trim()).ok_or_else(|| {
                    format!("{fc:?} is not a functional constraint, such as ST, MX, SP, CF or CO")
                })?;
                (reference.trim(), Some(fc))
            }
            None => (text, None),
        };
        let parsed = ObjectReference::parse(reference)
            .map_err(|e| format!("{reference:?} is not an IEC 61850 reference: {e:?}"))?;
        let fc = match (fc, parsed.fc) {
            (Some(given), Some(own)) if given != own => {
                return Err(format!(
                    "{reference} is under {}, not {}",
                    own.as_str(),
                    given.as_str()
                ))
            }
            (Some(fc), _) | (None, Some(fc)) => fc,
            (None, None) => {
                return Err(format!(
                    "{reference}: give its functional constraint, as {reference}[MX]"
                ))
            }
        };
        let path: Vec<String> = reference
            .split_once(['.', '$'])
            .map(|(_, rest)| rest)
            .unwrap_or("")
            .split(['.', '$'])
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect();
        // The MMS form's constraint is the part after the node.
        let path = if parsed.fc.is_some() {
            path.into_iter().skip(1).collect()
        } else {
            path
        };
        if path.is_empty() {
            return Err(format!(
                "{reference} is a logical node: name a data object in it, as {}/{}.Mod.stVal[ST]",
                parsed.ld, parsed.ln
            ));
        }
        Ok(Source {
            ld: parsed.ld.to_string(),
            ln: parsed.ln.to_string(),
            fc,
            path,
        })
    }

    /// The reference as IEC 61850 writes it, `IED1LD0/MMXU1.TotW.mag.f`.
    pub fn reference(&self) -> String {
        format!("{}/{}.{}", self.ld, self.ln, self.path.join("."))
    }

    /// The MMS name, `IED1LD0/MMXU1$MX$TotW$mag$f`, which also says the
    /// constraint.
    pub fn mms(&self) -> String {
        mms(&self.ld, &self.ln, self.fc, &self.path)
    }

    /// The MMS name of its data object, `IED1LD0/MMXU1$MX$TotW`.
    pub fn object(&self) -> String {
        mms(&self.ld, &self.ln, self.fc, &self.path[..1])
    }

    /// A control: an object operated through its `Oper`.
    pub fn is_control(&self) -> bool {
        self.fc == Fc::CO
    }

    /// As a point names it, `IED1LD0/MMXU1.TotW.mag.f[MX]`.
    pub fn shown(&self) -> String {
        format!("{}[{}]", self.reference(), self.fc.as_str())
    }
}

/// The MMS name of `path` under `ld/ln`, constraint `fc`.
pub(super) fn mms(ld: &str, ln: &str, fc: Fc, path: &[String]) -> String {
    let mut name = format!("{ld}/{ln}${}", fc.as_str());
    for part in path {
        name.push('$');
        name.push_str(part);
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn either_form_reads_the_same() {
        let a = Source::parse("IED1LD0/MMXU1.TotW.mag.f[MX]").unwrap();
        let b = Source::parse(" IED1LD0/MMXU1$MX$TotW$mag$f ").unwrap();
        assert_eq!(a, b);
        assert_eq!(a.fc, Fc::MX);
        assert_eq!(a.path, ["TotW", "mag", "f"]);
        assert_eq!(a.reference(), "IED1LD0/MMXU1.TotW.mag.f");
        assert_eq!(a.mms(), "IED1LD0/MMXU1$MX$TotW$mag$f");
        assert_eq!(a.object(), "IED1LD0/MMXU1$MX$TotW");
        assert_eq!(a.shown(), "IED1LD0/MMXU1.TotW.mag.f[MX]");
        assert!(!a.is_control());
        let c = Source::parse("IED1LD0/CSWI1.Pos[CO]").unwrap();
        assert!(c.is_control());
        assert_eq!(c.path, ["Pos"]);
        let h = Source::parse("LD0/MHAI1.HA.phsAHar(2).cVal.mag.f[MX]").unwrap();
        assert_eq!(h.path, ["HA", "phsAHar(2)", "cVal", "mag", "f"]);
        assert_eq!(h.mms(), "LD0/MHAI1$MX$HA$phsAHar(2)$cVal$mag$f");
    }

    #[test]
    fn a_source_says_its_constraint_and_an_object() {
        for (bad, says) in [
            ("IED1LD0/MMXU1.TotW.mag.f", "functional constraint"),
            ("IED1LD0/MMXU1.TotW[QQ]", "not a functional constraint"),
            ("IED1LD0/MMXU1$MX$TotW[ST]", "is under MX"),
            ("IED1LD0/MMXU1[MX]", "logical node"),
            ("MMXU1.TotW[MX]", "not an IEC 61850 reference"),
            ("IED1LD0/MMXU1.To tW[MX]", "not an IEC 61850 reference"),
        ] {
            let e = Source::parse(bad).unwrap_err();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }
}
