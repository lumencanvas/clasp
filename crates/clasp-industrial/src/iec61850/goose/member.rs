//! A GOOSE point's source: a member of a GOOSE control block's data set.
//!
//! `BAY1LD0/LLN0$GO$gcbTrip[0]` is the first member of the data set
//! `gcbTrip` sends, `[0.1]` the second part of a structured member (a
//! whole data object, `PTRC1.Tr[ST]`, is a structure of its attributes),
//! and `q[2]` after it names the member, or part, that holds its quality:
//! `BAY1LD0/LLN0$GO$gcbTrip[1]q[2]`. GOOSE sends its members by place,
//! with no names, so the place is the source; an SCL file gives the names.

use std::fmt;

/// How deep a member's parts are followed.
const DEEPEST: usize = 8;

/// A member of a GOOSE stream's data set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    /// The control block, `BAY1LD0/LLN0$GO$gcbTrip`, as its frames name it.
    pub gocb: String,
    /// The member's place in the data set, then the part's in it.
    pub path: Vec<usize>,
    /// Where its quality is, when the data set carries it.
    pub quality: Option<Vec<usize>>,
}

impl Member {
    pub fn parse(text: &str) -> Result<Member, String> {
        let text = text.trim();
        let wrong = || {
            format!(
                "{text:?}: name a GOOSE member as its control block and its place in the \
                 data set, BAY1LD0/LLN0$GO$gcbTrip[0], with q[1] after it for the member \
                 holding its quality"
            )
        };
        let (gocb, rest) = text.split_once('[').ok_or_else(wrong)?;
        let gocb = control_block(gocb).ok_or_else(wrong)?;
        let (path, rest) = rest.split_once(']').ok_or_else(wrong)?;
        let path = places(path).ok_or_else(wrong)?;
        let quality = match rest.trim() {
            "" => None,
            q => {
                let inner = q
                    .strip_prefix("q[")
                    .and_then(|q| q.strip_suffix(']'))
                    .ok_or_else(wrong)?;
                Some(places(inner).ok_or_else(wrong)?)
            }
        };
        if quality.as_ref() == Some(&path) {
            return Err(format!("{text:?}: a member is not its own quality"));
        }
        Ok(Member {
            gocb,
            path,
            quality,
        })
    }
}

/// `LD/LN$GO$name`, or `LD/LN.name` as SCL tools print it, in the form a
/// frame's `gocbRef` takes.
pub fn control_block(text: &str) -> Option<String> {
    let text = text.trim();
    let (ld, rest) = text.split_once('/')?;
    if ld.is_empty() || ld.contains(char::is_whitespace) {
        return None;
    }
    let (ln, name) = match rest.split_once("$GO$") {
        Some(parts) => parts,
        None => rest.split_once('.')?,
    };
    let fine = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    (fine(ln) && fine(name)).then(|| format!("{ld}/{ln}$GO${name}"))
}

fn places(text: &str) -> Option<Vec<usize>> {
    let path: Vec<usize> = text
        .split('.')
        .map(|n| n.trim().parse::<u16>().ok().map(usize::from))
        .collect::<Option<_>>()?;
    (!path.is_empty() && path.len() <= DEEPEST).then_some(path)
}

fn dotted(path: &[usize]) -> String {
    path.iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(".")
}

impl fmt::Display for Member {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}[{}]", self.gocb, dotted(&self.path))?;
        if let Some(q) = &self.quality {
            write!(f, "q[{}]", dotted(q))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_member_is_its_control_block_and_place() {
        let m = Member::parse("BAY1LD0/LLN0$GO$gcbTrip[1]q[2]").unwrap();
        assert_eq!(m.gocb, "BAY1LD0/LLN0$GO$gcbTrip");
        assert_eq!(m.path, [1]);
        assert_eq!(m.quality, Some(vec![2]));
        assert_eq!(m.to_string(), "BAY1LD0/LLN0$GO$gcbTrip[1]q[2]");
        // As SCL tools print the block, and a part of a structure.
        let m = Member::parse(" BAY1LD0/LLN0.gcbTrip[0.0] q[0.1] ").unwrap();
        assert_eq!(m.to_string(), "BAY1LD0/LLN0$GO$gcbTrip[0.0]q[0.1]");
        for wrong in [
            "BAY1LD0/LLN0$GO$gcbTrip",
            "BAY1LD0/LLN0$GO$gcbTrip[]",
            "BAY1LD0/LLN0$GO$gcbTrip[x]",
            "BAY1LD0/LLN0$GO$gcbTrip[0]q",
            "BAY1LD0/LLN0$GO$gcbTrip[0]w[1]",
            "LLN0$GO$gcbTrip[0]",
            "BAY1LD0/LLN0$GO$[0]",
            "BAY1LD0/LLN0$GO$gcbTrip[0.1.2.3.4.5.6.7.8]",
            "BAY1LD0/LLN0$GO$gcbTrip[70000]",
        ] {
            assert!(Member::parse(wrong).is_err(), "{wrong}");
        }
        assert!(Member::parse("BAY1LD0/LLN0$GO$gcbTrip[1]q[1]")
            .unwrap_err()
            .contains("not its own quality"));
    }
}
