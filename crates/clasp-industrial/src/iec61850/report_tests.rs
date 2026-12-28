//! A report put to the block it is of, and its points' readings.

use super::model::{Known, Place, Reporting};
use super::*;
use iec61850_kit::client::{OptFlds, Report, ReportEntry};
use iec61850_kit::proto::data::Value as Mms;
use serde_json::json;

const SET: &str = "BAY1LD0/LLN0$dsStatus";

fn driver() -> Iec61850Driver {
    let options = json!({"points": [
        {"name": "a", "source": "BAY1LD0/XCBR1.Pos.stVal[ST]"},
        {"name": "b", "source": "BAY1LD0/XCBR2.Pos.stVal[ST]"},
    ]});
    let device = Device::build(&options, &Iec61850Sources, OPTIONS, "/iec61850").unwrap();
    let settings = Settings::from_options("127.0.0.1", &options).unwrap();
    let mut d = Iec61850Driver::new(settings, &device).unwrap();
    let block = |name: &str, point: usize| Reporting {
        reference: format!("BAY1LD0/LLN0$BR${name}"),
        rpt_id: name.into(),
        data_set: SET.into(),
        places: vec![
            Place {
                member: 0,
                point,
                steps: Vec::new(),
                quality: false,
            },
            Place {
                member: 1,
                point,
                steps: Vec::new(),
                quality: true,
            },
        ],
    };
    d.learned(model::Learned {
        points: vec![Known::default(), Known::default()],
        reports: vec![block("A", 0), block("B", 1)],
        early: Vec::new(),
    });
    d
}

fn report(rpt_id: &str, data_set: Option<&str>, entries: Vec<(usize, Mms)>) -> Report {
    Report {
        rpt_id: rpt_id.into(),
        opt_flds: OptFlds::default(),
        seq_num: None,
        time_of_entry: None,
        data_set: data_set.map(String::from),
        buf_ovfl: None,
        entry_id: Some(vec![7]),
        conf_rev: None,
        sub_seq_num: None,
        more_segments_follow: false,
        inclusion: (0, Vec::new()),
        entries: entries
            .into_iter()
            .map(|(index, value)| ReportEntry {
                index,
                reference: None,
                value,
                reason: None,
            })
            .collect(),
    }
}

#[test]
fn two_blocks_on_one_data_set_are_told_apart_by_their_rpt_id() {
    let mut d = driver();
    let mut out = Vec::new();
    d.report(
        &report("B", Some(SET), vec![(0, Mms::Integer(2))]),
        &mut out,
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].0, 1);
    assert_eq!(d.entries.get("BAY1LD0/LLN0$BR$B"), Some(&vec![7]));
    assert!(!d.entries.contains_key("BAY1LD0/LLN0$BR$A"));

    // An RptID of no block, with the data set: the first block of it.
    out.clear();
    d.report(
        &report("other", Some(SET), vec![(0, Mms::Integer(1))]),
        &mut out,
    );
    assert_eq!(out[0].0, 0);

    // A block's RptID with another data set is not that block's.
    out.clear();
    d.report(
        &report("A", Some("BAY1LD0/LLN0$dsMeas"), vec![(0, Mms::Integer(1))]),
        &mut out,
    );
    assert!(out.is_empty());
}

#[test]
fn a_quality_with_no_value_leaves_the_point_to_be_read() {
    let mut d = driver();
    let mut out = Vec::new();
    d.report(
        &report(
            "A",
            None,
            vec![(
                1,
                Mms::BitString {
                    unused: 3,
                    bytes: vec![0, 0],
                },
            )],
        ),
        &mut out,
    );
    assert!(out.is_empty());
    assert!(!d.heard_once[0]);
    // A value the gateway cannot take is bad, and heard.
    let long = Mms::BitString {
        unused: 0,
        bytes: vec![0; 9],
    };
    d.report(&report("A", None, vec![(0, long)]), &mut out);
    assert!(matches!(out[0], (0, Reading::Bad(_))), "{out:?}");
    assert!(d.heard_once[0]);
}
