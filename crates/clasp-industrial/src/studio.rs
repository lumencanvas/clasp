//! Studio 5000 tag exports as points.
//!
//! Logix Designer (Studio 5000, and RSLogix 5000 before it) exports a
//! controller's tags as CSV: `remark` rows and a version row, then the
//! header TYPE, SCOPE, NAME, DESCRIPTION, DATATYPE, SPECIFIER, ATTRIBUTES
//! and a row for each tag. Each TAG row of a value, and each ALIAS row,
//! becomes a point: a name made from the tag's (with its program's in
//! front, for a program's tag), the tag's name as its source
//! (`Program:MainProgram.Step` for a program's), its type and its
//! description. Structures and arrays are left out, since a point is one
//! value (browse the controller for their members), and so is a tag whose
//! External Access is None, which cannot be read.

use std::collections::HashSet;

use crate::browse::point_name;
use crate::datatype::Kind;
use crate::point::PointConfig;

/// The points of a tag export, or none when `records` (as the CSV reader
/// splits them, with their rows) are not one.
pub fn points(records: &[(usize, Vec<String>)]) -> Option<Result<Vec<PointConfig>, String>> {
    let mut rows = records
        .iter()
        .filter(|(_, fields)| !fields.iter().all(|f| f.trim().is_empty()));
    let (_, header) = rows.by_ref().find(|(_, fields)| !preamble(fields))?;
    let header: Vec<String> = header
        .iter()
        .map(|h| h.trim().to_ascii_lowercase())
        .collect();
    let at = |name: &str| header.iter().position(|h| h == name);
    let (Some(kind_at), Some(scope_at), Some(name_at), Some(type_at)) =
        (at("type"), at("scope"), at("name"), at("datatype"))
    else {
        return None;
    };
    let (said_at, attributes_at) = (at("description"), at("attributes"));
    let mut taken = HashSet::new();
    let mut points = Vec::new();
    for (row, fields) in rows {
        let get = |i: Option<usize>| {
            i.and_then(|i| fields.get(i))
                .map(|f| f.trim())
                .unwrap_or_default()
        };
        let alias = match get(Some(kind_at)).to_ascii_uppercase().as_str() {
            "TAG" => false,
            "ALIAS" => true,
            _ => continue,
        };
        let tag = get(Some(name_at));
        if tag.is_empty() {
            return Some(Err(format!("row {row}: a tag with no name")));
        }
        let access: String = get(attributes_at)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_lowercase();
        if access.contains("externalaccess:=none") {
            continue;
        }
        let data_type = get(Some(type_at));
        let kind = match value_type(data_type) {
            Some(kind) => kind,
            None if alias => None,
            None => continue,
        };
        let scope = get(Some(scope_at));
        let (name, source) = if scope.is_empty() {
            (tag.to_string(), tag.to_string())
        } else {
            (format!("{scope}.{tag}"), format!("Program:{scope}.{tag}"))
        };
        let said = get(said_at).replace("$N", " ").replace("$n", " ");
        points.push(PointConfig {
            name: point_name(&name, &mut taken),
            source,
            kind,
            description: Some(said.trim().to_string()).filter(|s| !s.is_empty()),
            ..Default::default()
        });
    }
    Some(Ok(points))
}

/// A row before the header: a remark, or the format's version.
fn preamble(fields: &[String]) -> bool {
    let first = fields.first().map(|f| f.trim()).unwrap_or_default();
    first.eq_ignore_ascii_case("remark")
        || (fields.iter().skip(1).all(|f| f.trim().is_empty()) && first.parse::<f64>().is_ok())
}

/// The point type of a tag of `data_type`, `Some(None)` for a STRING
/// (text, as the controller says), or none for a structure or an array.
fn value_type(data_type: &str) -> Option<Option<String>> {
    if data_type.eq_ignore_ascii_case("string") {
        return Some(None);
    }
    if data_type.contains('[') {
        return None;
    }
    let kind = Kind::parse(data_type, None).ok()?;
    matches!(
        kind,
        Kind::Bool
            | Kind::Int8
            | Kind::Uint8
            | Kind::Int16
            | Kind::Uint16
            | Kind::Int32
            | Kind::Uint32
            | Kind::Int64
            | Kind::Uint64
            | Kind::Float32
            | Kind::Float64
    )
    .then(|| Some(kind.name().to_string()))
}

#[cfg(test)]
mod tests {
    use crate::csv::points_from_csv;

    const EXPORT: &str = "remark,\"CSV-Import-Export\"\r
remark,\"Date = Sun Dec 27 09:12:40 2026\"\r
remark,\"Version = RSLogix 5000 v33.01\"\r
remark,\"Owner = \"\r
remark,\"Company = \"\r
0.3\r
TYPE,SCOPE,NAME,DESCRIPTION,DATATYPE,SPECIFIER,ATTRIBUTES\r
TAG,,Line_Speed,\"Conveyor speed$Nin m/min\",REAL,,\"(RADIX := Float, Constant := false, ExternalAccess := Read/Write)\"\r
TAG,,Run_Cmd,\"\",BOOL,,\"(RADIX := Decimal, Constant := false, ExternalAccess := Read/Write)\"\r
TAG,,Line_Name,\"\",STRING,,\"(Constant := false, ExternalAccess := Read Only)\"\r
TAG,,Recipe,\"\",DINT[10],,\"(RADIX := Decimal, Constant := false, ExternalAccess := Read/Write)\"\r
TAG,,Pump,\"Feed pump\",Motor,,\"(Constant := false, ExternalAccess := Read/Write)\"\r
TAG,,Hidden,\"\",DINT,,\"(RADIX := Decimal, Constant := false, ExternalAccess := None)\"\r
ALIAS,,Start_PB,\"Start button\",,Local:1:I.Data.0,\"(RADIX := Decimal, ExternalAccess := Read/Write)\"\r
COMMENT,,Pump,\"Amps\",,Pump.Amps,\r
TAG,MainProgram,Step,\"\",INT,,\"(RADIX := Decimal, Constant := false, ExternalAccess := Read/Write)\"\r
TAG,MainProgram,Line_Speed,\"\",LREAL,,\"(RADIX := Float, ExternalAccess := Read/Write)\"\r
";

    #[test]
    fn a_studio_5000_tag_export_reads_as_points() {
        let points = points_from_csv(EXPORT).unwrap();
        let summary: Vec<_> = points
            .iter()
            .map(|p| (p.name.as_str(), p.source.as_str(), p.kind.as_deref()))
            .collect();
        assert_eq!(
            summary,
            [
                ("line_speed", "Line_Speed", Some("float32")),
                ("run_cmd", "Run_Cmd", Some("bool")),
                ("line_name", "Line_Name", None),
                ("start_pb", "Start_PB", None),
                (
                    "mainprogram.step",
                    "Program:MainProgram.Step",
                    Some("int16")
                ),
                (
                    "mainprogram.line_speed",
                    "Program:MainProgram.Line_Speed",
                    Some("float64")
                ),
            ]
        );
        assert_eq!(
            points[0].description.as_deref(),
            Some("Conveyor speed in m/min")
        );
        assert_eq!(points[1].description, None);
        assert_eq!(points[3].description.as_deref(), Some("Start button"));
    }

    #[test]
    fn a_table_with_a_type_column_is_not_an_export() {
        let points = points_from_csv("name,source,type\ntemp,40001,float32\n").unwrap();
        assert_eq!(points[0].kind.as_deref(), Some("float32"));
        let err =
            points_from_csv("remark,x\n0.3\nTYPE,SCOPE,NAME,DATATYPE\nTAG,,,DINT\n").unwrap_err();
        assert!(err.contains("row 4"), "{err}");
    }
}
