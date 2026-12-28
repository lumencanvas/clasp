use super::*;

const BAY: &str = include_str!("../../examples/iec61850_bay.icd");

fn found(points: &[PointConfig]) -> Vec<(String, String, String, Option<String>)> {
    points
        .iter()
        .map(|p| {
            (
                p.name.clone(),
                p.address.clone().unwrap_or_default(),
                p.source.clone(),
                p.access.clone(),
            )
        })
        .collect()
}

fn row(
    name: &str,
    address: &str,
    source: &str,
    write: bool,
) -> (String, String, String, Option<String>) {
    (
        name.into(),
        address.into(),
        source.into(),
        write.then(|| "write".to_string()),
    )
}

#[test]
fn a_bay_gives_its_data_sets_and_its_controls() {
    let points = read(BAY, None).unwrap();
    assert_eq!(
        found(&points),
        vec![
            row("mmxu1_totw", "mmxu1/totw", "BAY1LD0/MMXU1.TotW[MX]", false),
            row("mmxu1_hz", "mmxu1/hz", "BAY1LD0/MMXU1.Hz[MX]", false),
            row(
                "xcbr1_pos_stval",
                "xcbr1/pos/stval",
                "BAY1LD0/XCBR1.Pos.stVal[ST]",
                false
            ),
            row("ptrc1_tr", "ptrc1/tr", "BAY1LD0/PTRC1.Tr[ST]", false),
            row(
                "cswi1_pos_stval",
                "cswi1/pos/stval",
                "BAY1LD0/CSWI1.Pos.stVal[ST]",
                false
            ),
            row(
                "cswi1_pos_operate",
                "cswi1/pos/operate",
                "BAY1LD0/CSWI1.Pos[CO]",
                true
            ),
            row(
                "cswi2_pos_stval",
                "cswi2/pos/stval",
                "BAY1LD0/CSWI2.Pos.stVal[ST]",
                false
            ),
            row(
                "cswi2_pos_operate",
                "cswi2/pos/operate",
                "BAY1LD0/CSWI2.Pos[CO]",
                true
            ),
        ]
    );
    // Every source reads as a point's source.
    for p in &points {
        super::super::source::Source::parse(&p.source).unwrap();
    }
}

/// The bay with units, descriptions, a member naming one
/// element of an array and a second logical device.
fn rich() -> String {
    BAY.replace(
        r#"<DA name="t" fc="MX" bType="Timestamp"/>"#,
        r#"<DA name="t" fc="MX" bType="Timestamp"/>
      <DA name="units" fc="CF" bType="Struct" type="Unit_T"/>
      <DA name="d" fc="DC" bType="VisString255"/>"#,
    )
    .replace(
        r#"<LN lnClass="MMXU" inst="1" prefix="" lnType="MMXU_T"/>"#,
        r#"<LN lnClass="MMXU" inst="1" prefix="" lnType="MMXU_T">
      <DOI name="TotW"><SDI name="units"><DAI name="SIUnit"><Val>W</Val></DAI><DAI name="multiplier"><Val>k</Val></DAI></SDI><DAI name="d"><Val>Feeder power</Val></DAI></DOI>
      <DOI name="Hz"><SDI name="units"><DAI name="SIUnit"><Val>33</Val></DAI></SDI></DOI>
    </LN>"#,
    )
    .replace(
        r#"<DAType id="AnalogueValue_T">"#,
        r#"<DAType id="Unit_T"><BDA name="SIUnit" bType="Enum" type="SIUnit_E"/><BDA name="multiplier" bType="Enum" type="Multiplier_E"/></DAType>
    <EnumType id="SIUnit_E"><EnumVal ord="1">none</EnumVal><EnumVal ord="33">Hz</EnumVal><EnumVal ord="62">W</EnumVal></EnumType>
    <EnumType id="Multiplier_E"><EnumVal ord="0">none</EnumVal><EnumVal ord="3">k</EnumVal></EnumType>
    <DAType id="AnalogueValue_T">"#,
    )
    .replace(
        r#"<FCDA ldInst="LD0" lnClass="XCBR" lnInst="1" doName="Pos" daName="q" fc="ST"/>"#,
        r#"<FCDA ldInst="LD0" lnClass="XCBR" lnInst="1" doName="Pos" daName="q" fc="ST"/>
        <FCDA ldInst="LD1" lnClass="GGIO" lnInst="1" doName="Ind" daName="stVal" fc="ST" ix="2"/>"#,
    )
    .replace(
        "</LDevice></Server>",
        r#"</LDevice>
    <LDevice inst="LD1"><LN0 lnClass="LLN0" inst="" lnType="LLN0_T"/><LN lnClass="GGIO" inst="1" prefix="" lnType="GGIO_T"/></LDevice></Server>"#,
    )
    .replace(
        r#"<LNodeType id="LLN0_T""#,
        r#"<LNodeType id="GGIO_T" lnClass="GGIO"><DO name="Ind" type="ARR_T"/></LNodeType>
    <DOType id="ARR_T" cdc="SPS"><DA name="stVal" fc="ST" bType="BOOLEAN" count="4"/><DA name="q" fc="ST" bType="Quality"/></DOType>
    <LNodeType id="LLN0_T""#,
    )
}

#[test]
fn units_descriptions_and_array_elements_come_from_the_file() {
    let points = read(&rich(), Some("BAY1")).unwrap();
    let power = points.iter().find(|p| p.source.contains("TotW")).unwrap();
    assert_eq!(power.unit.as_deref(), Some("kW"));
    assert_eq!(power.description.as_deref(), Some("Feeder power"));
    // Two logical devices: the device is in the address and the name.
    assert_eq!(power.address.as_deref(), Some("bay1ld0/mmxu1/totw"));
    assert_eq!(power.name, "bay1ld0_mmxu1_totw");
    let hz = points.iter().find(|p| p.source.contains(".Hz")).unwrap();
    assert_eq!(hz.unit.as_deref(), Some("Hz"));
    let element = points.iter().find(|p| p.source.contains("GGIO1")).unwrap();
    assert_eq!(element.source, "BAY1LD1/GGIO1.Ind.stVal(2)[ST]");
    super::super::source::Source::parse(&element.source).unwrap();
}

#[test]
fn a_file_of_several_ieds_wants_one_named() {
    let two = BAY.replace(
        "<DataTypeTemplates>",
        &format!(
            "{}\n  <DataTypeTemplates>",
            BAY[BAY.find("<IED ").unwrap()..BAY.find("</IED>").unwrap() + 6]
                .replace("name=\"BAY1\"", "name=\"BAY2\"")
        ),
    );
    let e = read(&two, None).unwrap_err();
    assert!(e.contains("2 IEDs (BAY1, BAY2)"), "{e}");
    let e = read(&two, Some("BAY9")).unwrap_err();
    assert!(e.contains("no IED \"BAY9\""), "{e}");
    let second = read(&two, Some("BAY2")).unwrap();
    assert!(second.iter().all(|p| p.source.starts_with("BAY2LD0/")));
    assert!(read("<nope", None).unwrap_err().starts_with("scl:"));
}
