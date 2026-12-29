//! Points from a CSV table, as PLC tools and spreadsheets export them.
//!
//! The first row names the columns; `name` and `source` are needed, the
//! rest are optional and may come in any order: `address`, `type`,
//! `length`, `order`, `gain`, `offset`, `deadband`, `unit`, `min`, `max`,
//! `access`, `group`, `arm`, `description`. Fields may be quoted, with `""`
//! for a quote inside. Commas, semicolons or tabs separate fields,
//! whichever the header uses most. Empty rows and rows starting with `#`
//! are skipped. A TIA Portal tag table is taken too (see [`crate::tia`]),
//! a Studio 5000 tag export (see [`crate::studio`]), and an ETS group
//! address export (see [`crate::ets`]).

use crate::point::{DeadbandConfig, PointConfig, ScaleConfig};

const COLUMNS: &[&str] = &[
    "name",
    "address",
    "source",
    "type",
    "length",
    "order",
    "gain",
    "offset",
    "deadband",
    "unit",
    "min",
    "max",
    "access",
    "group",
    "arm",
    "description",
];

/// The points in `text`. Errors name the row (counting the header as 1).
pub fn points_from_csv(text: &str) -> Result<Vec<PointConfig>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    // On a tie the last wins: a comma, as before tabs were taken.
    let delimiter = ['\t', ';', ',']
        .into_iter()
        .max_by_key(|d| first.matches(*d).count())
        .unwrap_or(',');
    let records = records(text, delimiter)?;
    if let Some(points) = crate::studio::points(&records) {
        return points;
    }
    if let Some(points) = crate::ets::points(&records) {
        return points;
    }
    let mut rows = records.into_iter();
    let Some((_, header)) = rows.next() else {
        return Err("the CSV is empty".into());
    };
    let header: Vec<String> = header
        .iter()
        .map(|h| h.trim().to_ascii_lowercase())
        .collect();
    let tia = crate::tia::columns(&header);
    let from_tia = tia.is_some();
    let header = tia.unwrap_or(header);
    if let Some(unknown) = header
        .iter()
        .find(|h| !h.is_empty() && !COLUMNS.contains(&h.as_str()))
    {
        return Err(format!(
            "column {unknown:?} is not one of {}",
            COLUMNS.join(", ")
        ));
    }
    for needed in ["name", "source"] {
        if !header.iter().any(|h| h == needed) {
            return Err(format!("the CSV needs a {needed:?} column"));
        }
    }

    let mut points = Vec::new();
    for (row, fields) in rows {
        if fields.iter().all(|f| f.trim().is_empty()) || fields[0].trim_start().starts_with('#') {
            continue;
        }
        let get = |column: &str| {
            header
                .iter()
                .position(|h| h == column)
                .and_then(|i| fields.get(i))
                .map(|f| f.trim())
                .filter(|f| !f.is_empty())
        };
        let number = |column: &str| -> Result<Option<f64>, String> {
            get(column)
                .map(|f| {
                    f.parse::<f64>()
                        .map_err(|_| format!("row {row}: {column} {f:?} is not a number"))
                })
                .transpose()
        };
        let text = |column: &str| get(column).map(str::to_string);
        let gain = number("gain")?;
        let offset = number("offset")?;
        let range = match (number("min")?, number("max")?) {
            (Some(low), Some(high)) => Some([low, high]),
            (None, None) => None,
            _ => return Err(format!("row {row}: give both min and max, or neither")),
        };
        let deadband = get("deadband").map(|d| match d.parse::<f64>() {
            Ok(n) => DeadbandConfig::Absolute(n),
            Err(_) => DeadbandConfig::Text(d.to_string()),
        });
        let length = get("length")
            .map(|f| {
                f.parse::<u16>()
                    .map_err(|_| format!("row {row}: length {f:?} is not a whole number"))
            })
            .transpose()?;
        let mut point = PointConfig {
            name: text("name").ok_or_else(|| format!("row {row}: no name"))?,
            address: text("address"),
            source: text("source").ok_or_else(|| format!("row {row}: no source"))?,
            kind: text("type"),
            length,
            order: text("order"),
            scale: (gain.is_some() || offset.is_some()).then(|| ScaleConfig::Linear {
                gain: gain.unwrap_or(1.0),
                offset: offset.unwrap_or(0.0),
            }),
            deadband,
            unit: text("unit"),
            range,
            access: text("access"),
            group: text("group"),
            arm: number("arm")?,
            description: text("description"),
        };
        if from_tia {
            crate::tia::tidy(&mut point);
        }
        points.push(point);
    }
    Ok(points)
}

/// The records of `text`, each with the row it starts on.
fn records(text: &str, delimiter: char) -> Result<Vec<(usize, Vec<String>)>, String> {
    let mut records = Vec::new();
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut row = 1;
    let mut start = 1;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            }
            '"' if field.trim().is_empty() => {
                field.clear();
                quoted = true;
            }
            '\n' if quoted => {
                row += 1;
                field.push('\n');
            }
            '\r' if !quoted => {}
            '\n' => {
                fields.push(std::mem::take(&mut field));
                records.push((start, std::mem::take(&mut fields)));
                row += 1;
                start = row;
            }
            c if c == delimiter && !quoted => fields.push(std::mem::take(&mut field)),
            c => field.push(c),
        }
    }
    if quoted {
        return Err(format!("row {start}: a quote is not closed"));
    }
    if !field.is_empty() || !fields.is_empty() {
        fields.push(field);
        records.push((start, fields));
    }
    Ok(records
        .into_iter()
        .filter(|(_, f)| !(f.len() == 1 && f[0].trim().is_empty()))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_with_quotes_and_crlf_reads() {
        let text = "name,source,type,gain,unit,min,max,description\r\n\
                    temp,40001,int16,0.1,C,0,150,\"Tank, top\"\r\n\
                    \r\n\
                    # a comment row\r\n\
                    run,00001,,,,,,\"says \"\"on\"\"\"\r\n";
        let points = points_from_csv(text).unwrap();
        assert_eq!(points.len(), 2);
        assert_eq!(points[0].name, "temp");
        assert_eq!(points[0].kind.as_deref(), Some("int16"));
        assert_eq!(
            points[0].scale,
            Some(ScaleConfig::Linear {
                gain: 0.1,
                offset: 0.0
            })
        );
        assert_eq!(points[0].range, Some([0.0, 150.0]));
        assert_eq!(points[0].description.as_deref(), Some("Tank, top"));
        assert_eq!(points[1].kind, None);
        assert_eq!(points[1].description.as_deref(), Some("says \"on\""));
    }

    #[test]
    fn semicolons_and_any_column_order_read() {
        let points = points_from_csv("Source;Name;Deadband\nhr:4;speed;2%\n").unwrap();
        assert_eq!(points[0].name, "speed");
        assert_eq!(points[0].source, "hr:4");
        assert_eq!(points[0].deadband, Some(DeadbandConfig::Text("2%".into())));
    }

    #[test]
    fn mistakes_name_the_row() {
        assert!(points_from_csv("name,where\n")
            .unwrap_err()
            .contains("where"));
        assert!(points_from_csv("name,type\nx,int16\n")
            .unwrap_err()
            .contains("source"));
        assert_eq!(
            points_from_csv("name,source,min\na,40001,3\n").unwrap_err(),
            "row 2: give both min and max, or neither"
        );
        assert_eq!(
            points_from_csv("name,source,gain\na,40001,x\nb,40002,y\n").unwrap_err(),
            "row 2: gain \"x\" is not a number"
        );
        assert!(points_from_csv("name,source\n\"a,40001\n")
            .unwrap_err()
            .contains("not closed"));
    }
}
