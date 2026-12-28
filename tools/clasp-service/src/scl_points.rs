//! The points an IED's SCL file gives, for the app's points table: the
//! same points the IEC 61850 gateway makes from its `scl` option, or the
//! GOOSE gateway's, with the options the file gives each (the IED's
//! addressing, or the GOOSE streams' addresses).

/// The points `scl` gives `protocol` (`iec61850` unless said).
pub fn points(
    protocol: Option<&str>,
    scl: &str,
    ied: Option<&str>,
) -> Result<serde_json::Value, String> {
    match protocol.unwrap_or("iec61850") {
        "iec61850" => mms(scl, ied),
        "iec61850-goose" => goose(scl, ied),
        other => Err(format!("{other} takes no SCL file")),
    }
}

#[cfg(feature = "iec61850")]
fn mms(scl: &str, ied: Option<&str>) -> Result<serde_json::Value, String> {
    let read = clasp_industrial::iec61850::read_scl(scl, ied)?;
    // The IED's addressing from the file, as the gateway's options.
    let mut options = serde_json::Map::new();
    if let Some(address) = &read.address {
        clasp_industrial::iec61850::addressing_options(address, &mut options);
    }
    Ok(serde_json::json!({ "points": read.points, "options": options }))
}

#[cfg(not(feature = "iec61850"))]
fn mms(scl: &str, ied: Option<&str>) -> Result<serde_json::Value, String> {
    let _ = (scl, ied);
    Err("this build of the bridge service has no IEC 61850".into())
}

#[cfg(feature = "iec61850-goose")]
fn goose(scl: &str, ied: Option<&str>) -> Result<serde_json::Value, String> {
    let read = clasp_industrial::iec61850::goose::read_scl(scl, ied)?;
    if read.points.is_empty() {
        return Err("scl: the file has no GOOSE data sets to make points of".into());
    }
    Ok(serde_json::json!({ "points": read.points, "options": { "streams": read.streams } }))
}

#[cfg(not(feature = "iec61850-goose"))]
fn goose(scl: &str, ied: Option<&str>) -> Result<serde_json::Value, String> {
    let _ = (scl, ied);
    Err("this build of the bridge service has no IEC 61850 GOOSE".into())
}

#[cfg(all(test, feature = "iec61850"))]
mod tests {
    #[test]
    fn a_bay_file_gives_its_points() {
        let scl = include_str!("../../../crates/clasp-industrial/examples/iec61850_bay.icd");
        let data = super::points(None, scl, None).unwrap();
        let points = data["points"].as_array().unwrap();
        assert!(points
            .iter()
            .any(|p| p["source"] == "BAY1LD0/CSWI1.Pos[CO]" && p["access"] == "write"));
        assert!(super::points(None, "<SCL/>", Some("X"))
            .unwrap_err()
            .contains("no IED"));
        assert!(super::points(Some("modbus"), scl, None).is_err());
    }

    #[cfg(feature = "iec61850-goose")]
    #[test]
    fn a_station_file_gives_its_goose() {
        let scl = include_str!("../../../crates/clasp-industrial/examples/goose_station.scd");
        let data = super::points(Some("iec61850-goose"), scl, None).unwrap();
        assert_eq!(data["points"].as_array().unwrap().len(), 3);
        assert_eq!(data["options"]["streams"][0]["mac"], "01-0C-CD-01-00-01");
        // A bay file has no GOOSE.
        let bay = include_str!("../../../crates/clasp-industrial/examples/iec61850_bay.icd");
        assert!(super::points(Some("iec61850-goose"), bay, None)
            .unwrap_err()
            .contains("no GOOSE"));
    }
}
