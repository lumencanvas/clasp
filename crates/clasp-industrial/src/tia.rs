//! TIA Portal tag tables as points.
//!
//! A PLC tag table exported from TIA Portal (and saved as CSV) has the
//! columns Name, Path, Data Type, Logical Address and Comment, then some
//! for HMI access; rows copied from its editor have Name, Data type,
//! Address and Comment among others, separated by tabs. German TIA Portal
//! names them Name, Datentyp, (Logische) Adresse and Kommentar. Either way
//! the name, type, address and comment are taken as a point's name, type,
//! source and description, and the other columns left out.

use crate::datatype::Kind;
use crate::point::PointConfig;

/// The header of a tag table, as [`points_from_csv`](crate::csv::points_from_csv)
/// reads columns (unread columns left empty), or none when `header` (in
/// lower case) is not a tag table's.
pub fn columns(header: &[String]) -> Option<Vec<String>> {
    let has = |names: &[&str]| header.iter().any(|h| names.contains(&h.as_str()));
    let tia = has(&["name"])
        && has(&["data type", "datentyp"])
        && has(&["logical address", "logische adresse", "address", "adresse"])
        && !has(&["source"]);
    tia.then(|| {
        header
            .iter()
            .map(|h| {
                match h.as_str() {
                    "name" => "name",
                    "data type" | "datentyp" => "type",
                    "logical address" | "logische adresse" | "address" | "adresse" => "source",
                    "comment" | "kommentar" => "description",
                    _ => "",
                }
                .to_string()
            })
            .collect()
    })
}

/// A point read from a tag table made one the gateway takes: its name
/// as letters, digits, `_`, `-` and `.`, and its S7 data type by the
/// gateway's name for it (`Int` is `int16`, `String[20]` a string of 20, a
/// timer or counter its word, `Time` its milliseconds).
pub fn tidy(point: &mut PointConfig) {
    point.name = point
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let Some(kind) = point.kind.as_deref().map(str::to_ascii_lowercase) else {
        return;
    };
    let (kind, length) = match kind.as_str() {
        "string" => ("string".to_string(), point.length.or(Some(254))),
        k if k.starts_with("string[") && k.ends_with(']') => {
            let n = k["string[".len()..k.len() - 1].trim().parse::<u16>().ok();
            ("string".to_string(), n.or(point.length))
        }
        "timer" | "counter" | "s5time" => ("uint16".to_string(), point.length),
        "time" => ("int32".to_string(), point.length),
        "char" => ("uint8".to_string(), point.length),
        k => match Kind::parse(k, None) {
            Ok(kind) => (kind.name().to_string(), point.length),
            Err(_) => (k.to_string(), point.length),
        },
    };
    point.kind = Some(kind);
    point.length = length;
}

#[cfg(test)]
mod tests {
    use crate::csv::points_from_csv;

    #[test]
    fn an_exported_tag_table_reads_as_points() {
        let export = "Name;Path;Data Type;Logical Address;Comment;Hmi Visible;Hmi Accessible;Hmi Writeable;Typeobject ID;Version ID\n\
                      Motor Run;Default tag table;Bool;%Q0.1;Starts the motor;True;True;True;;\n\
                      Speed;Default tag table;Int;%MW10;;True;True;True;;\n\
                      Label;Default tag table;String[20];%MB100;;True;True;True;;\n";
        let points = points_from_csv(export).unwrap();
        assert_eq!(points.len(), 3);
        assert_eq!(points[0].name, "Motor_Run");
        assert_eq!(points[0].source, "%Q0.1");
        assert_eq!(points[0].kind.as_deref(), Some("bool"));
        assert_eq!(points[0].description.as_deref(), Some("Starts the motor"));
        assert_eq!(points[1].kind.as_deref(), Some("int16"));
        assert_eq!(points[1].description, None);
        assert_eq!(
            (points[2].kind.as_deref(), points[2].length),
            (Some("string"), Some(20))
        );
    }

    #[test]
    fn rows_copied_from_the_editor_are_tab_separated_and_may_be_german() {
        let copied = "Name\tDatentyp\tAdresse\tRemanenz\tKommentar\n\
                      Not-Halt\tBool\t%I0.0\tFalse\tAus\n\
                      Laufzeit\tTime\t%MD20\tFalse\t\n";
        let points = points_from_csv(copied).unwrap();
        assert_eq!(points[0].name, "Not-Halt");
        assert_eq!(points[0].source, "%I0.0");
        assert_eq!(points[0].description.as_deref(), Some("Aus"));
        assert_eq!(points[1].kind.as_deref(), Some("int32"));
    }

    #[test]
    fn a_table_with_a_source_column_is_read_as_points_csv() {
        let ours = "name,source,address,type\ntemp,DB1.DBD0,line/temp,real\n";
        let points = points_from_csv(ours).unwrap();
        assert_eq!(points[0].address.as_deref(), Some("line/temp"));
    }
}
