//! ETS group address exports as points.
//!
//! ETS (5 and 6) exports a KNX project's group addresses as CSV in two
//! layouts. "1/1" has a row per group address with the columns Group
//! name, Address, Central, Unfiltered, Description, DatapointType and
//! Security. "3/1" has the columns Main, Middle and Sub with a row for
//! each main and middle group too (their addresses `1/-/-` and `1/2/-`).
//! Each group address becomes a point: its name as the point's, in the
//! 3/1 layout under its main and middle groups' names as the address
//! (`lighting/ground_floor/kitchen`), its address and datapoint type as
//! the source (`1/2/3 DPST-1-1`), and its description. A group address
//! without a datapoint type is kept with the address alone: the gateway
//! then asks for one, unless the point is made a bool.

use std::collections::HashSet;

use crate::browse::point_name;
use crate::point::PointConfig;

/// The points of a group address export, or none when `records` (as the
/// CSV reader splits them, with their rows) are not one.
pub fn points(records: &[(usize, Vec<String>)]) -> Option<Result<Vec<PointConfig>, String>> {
    let mut rows = records
        .iter()
        .filter(|(_, fields)| !fields.iter().all(|f| f.trim().is_empty()));
    let (_, header) = rows.next()?;
    let header: Vec<String> = header
        .iter()
        .map(|h| h.trim().to_ascii_lowercase().replace(' ', ""))
        .collect();
    let at = |name: &str| header.iter().position(|h| h == name);
    let address_at = at("address")?;
    let dpt_at = at("datapointtype").or_else(|| at("dpts"));
    let named_at = at("groupname");
    let levels = (at("main"), at("middle"), at("sub"));
    // Either layout's name columns, and its DatapointType column.
    let three = matches!(levels, (Some(_), Some(_), Some(_)));
    if dpt_at.is_none() || (named_at.is_none() && !three) {
        return None;
    }
    let said_at = at("description");
    let mut taken = HashSet::new();
    let mut points = Vec::new();
    let (mut main, mut middle) = (String::new(), String::new());
    for (row, fields) in rows {
        let get = |i: Option<usize>| {
            i.and_then(|i| fields.get(i))
                .map(|f| f.trim())
                .unwrap_or_default()
        };
        let address = get(Some(address_at));
        let parts: Vec<&str> = address.split('/').collect();
        if parts.len() != 3 {
            return Some(Err(format!(
                "row {row}: {address:?} is not a group address such as 1/2/3"
            )));
        }
        // A main or middle group's own row, in the 3/1 layout.
        if parts[1] == "-" {
            main = get(levels.0).to_string();
            middle.clear();
            continue;
        }
        if parts[2] == "-" {
            middle = get(levels.1).to_string();
            continue;
        }
        let name = if three { get(levels.2) } else { get(named_at) };
        let name = if name.is_empty() { address } else { name };
        let point = point_name(name, &mut taken);
        let folder: Vec<String> = [main.as_str(), middle.as_str()]
            .into_iter()
            .filter(|f| three && !f.is_empty())
            .map(|f| point_name(f, &mut HashSet::new()))
            .collect();
        let dpt = get(dpt_at);
        let source = match dpt.split(',').next().map(str::trim) {
            Some(dpt) if !dpt.is_empty() => format!("{address} {dpt}"),
            _ => address.to_string(),
        };
        points.push(PointConfig {
            address: (!folder.is_empty()).then(|| format!("{}/{point}", folder.join("/"))),
            name: point,
            source,
            description: Some(get(said_at).to_string()).filter(|s| !s.is_empty()),
            ..Default::default()
        });
    }
    Some(Ok(points))
}

#[cfg(test)]
mod tests {
    use crate::csv::points_from_csv;

    #[test]
    fn the_one_column_layout() {
        let csv = "\"Group name\";\"Address\";\"Central\";\"Unfiltered\";\"Description\";\"DatapointType\";\"Security\"\n\
                   \"Kitchen light\";\"1/1/1\";\"\";\"\";\"Ceiling\";\"DPST-1-1\";\"Auto\"\n\
                   \"Kitchen light\";\"1/1/2\";\"\";\"\";\"\";\"DPST-1-11\";\"Auto\"\n\
                   \"Room temperature\";\"3/0/1\";\"\";\"\";\"\";\"DPST-9-1\";\"Auto\"\n\
                   \"Spare\";\"4/0/0\";\"\";\"\";\"\";\"\";\"Auto\"\n";
        let points = points_from_csv(csv).unwrap();
        let got: Vec<_> = points
            .iter()
            .map(|p| (p.name.as_str(), p.source.as_str(), p.address.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("kitchen_light", "1/1/1 DPST-1-1", None),
                ("kitchen_light_2", "1/1/2 DPST-1-11", None),
                ("room_temperature", "3/0/1 DPST-9-1", None),
                ("spare", "4/0/0", None),
            ]
        );
        assert_eq!(points[0].description.as_deref(), Some("Ceiling"));
    }

    #[test]
    fn the_three_level_layout_names_folders() {
        let csv = "Main\tMiddle\tSub\tAddress\tCentral\tUnfiltered\tDescription\tDatapointType\tSecurity\n\
                   Lighting\t\t\t1/-/-\t\t\t\t\tAuto\n\
                   \tGround floor\t\t1/1/-\t\t\t\t\tAuto\n\
                   \t\tKitchen\t1/1/1\t\t\t\tDPST-1-1\tAuto\n\
                   \tFirst floor\t\t1/2/-\t\t\t\t\tAuto\n\
                   \t\tBedroom dimmer\t1/2/1\t\t\t\tDPST-5-1\tAuto\n";
        let points = points_from_csv(csv).unwrap();
        let got: Vec<_> = points
            .iter()
            .map(|p| (p.name.as_str(), p.source.as_str(), p.address.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                (
                    "kitchen",
                    "1/1/1 DPST-1-1",
                    Some("lighting/ground_floor/kitchen")
                ),
                (
                    "bedroom_dimmer",
                    "1/2/1 DPST-5-1",
                    Some("lighting/first_floor/bedroom_dimmer")
                ),
            ]
        );
    }

    #[test]
    fn a_plain_point_list_is_not_taken_as_one() {
        let points = points_from_csv("name,source\ntemp,1/0/1 9.001\n").unwrap();
        assert_eq!(points[0].source, "1/0/1 9.001");
    }
}
