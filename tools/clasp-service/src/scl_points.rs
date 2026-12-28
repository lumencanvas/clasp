//! The points an IED's SCL file gives, for the app's points table: the
//! same points the IEC 61850 gateway makes from its `scl` option.

#[cfg(feature = "iec61850")]
pub fn points(scl: &str, ied: Option<&str>) -> Result<serde_json::Value, String> {
    let points = clasp_industrial::iec61850::scl_points(scl, ied)?;
    Ok(serde_json::json!({ "points": points }))
}

#[cfg(not(feature = "iec61850"))]
pub fn points(scl: &str, ied: Option<&str>) -> Result<serde_json::Value, String> {
    let _ = (scl, ied);
    Err("this build of the bridge service has no IEC 61850".into())
}

#[cfg(all(test, feature = "iec61850"))]
mod tests {
    #[test]
    fn a_bay_file_gives_its_points() {
        let scl = include_str!("../../../crates/clasp-industrial/examples/iec61850_bay.icd");
        let data = super::points(scl, None).unwrap();
        let points = data["points"].as_array().unwrap();
        assert!(points
            .iter()
            .any(|p| p["source"] == "BAY1LD0/CSWI1.Pos[CO]" && p["access"] == "write"));
        assert!(super::points("<SCL/>", Some("X"))
            .unwrap_err()
            .contains("no IED"));
    }
}
