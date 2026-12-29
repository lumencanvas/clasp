use super::*;

const PROBE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<MTConnectDevices xmlns="urn:mtconnect.org:MTConnectDevices:2.2">
  <Header creationTime="2026-12-28T00:00:00Z" sender="test" instanceId="17" version="2.2.0" bufferSize="1024"/>
  <Devices>
    <Agent id="agent" name="Agent" uuid="a-1">
      <DataItems><DataItem category="EVENT" id="agent_avail" type="AVAILABILITY"/></DataItems>
    </Agent>
    <Device id="d1" name="VMC" uuid="m-1">
      <DataItems>
        <DataItem category="EVENT" id="avail" type="AVAILABILITY"/>
      </DataItems>
      <Components>
        <Axes id="axes" name="base">
          <Components>
            <Linear id="x" name="X">
              <DataItems>
                <DataItem category="SAMPLE" id="Xabs" name="Xact" type="POSITION" subType="ACTUAL" units="MILLIMETER"/>
                <DataItem category="CONDITION" id="Xtravel" type="POSITION"/>
              </DataItems>
            </Linear>
          </Components>
        </Axes>
        <Controller id="cont">
          <DataItems>
            <DataItem category="EVENT" id="limits" type="SPECIFICATION_LIMIT" representation="DATA_SET"/>
          </DataItems>
        </Controller>
      </Components>
    </Device>
  </Devices>
</MTConnectDevices>"#;

const CURRENT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<MTConnectStreams xmlns="urn:mtconnect.org:MTConnectStreams:1.3">
  <Header creationTime="2026-12-28T00:00:01Z" instanceId="17" bufferSize="1024" nextSequence="58" firstSequence="1" lastSequence="57"/>
  <Streams>
    <DeviceStream name="VMC" uuid="m-1">
      <ComponentStream component="Linear" name="X" componentId="x">
        <Samples>
          <Position dataItemId="Xabs" timestamp="2026-12-28T00:00:01Z" name="Xact" sequence="57" subType="ACTUAL">-430.14</Position>
          <PathPosition dataItemId="pos" timestamp="2026-12-28T00:00:01Z" sequence="40">1 2.5 -3</PathPosition>
          <Temperature dataItemId="temp" timestamp="2026-12-28T00:00:01Z" sequence="3">UNAVAILABLE</Temperature>
        </Samples>
        <Condition>
          <Fault dataItemId="Xtravel" timestamp="2026-12-28T00:00:01Z" sequence="50" type="POSITION" nativeCode="2001" qualifier="HIGH">Over travel</Fault>
          <Normal dataItemId="Xload" timestamp="2026-12-28T00:00:01Z" sequence="5" type="LOAD"/>
        </Condition>
      </ComponentStream>
      <ComponentStream component="Device" name="VMC" componentId="d1">
        <Events>
          <Availability dataItemId="avail" timestamp="2026-12-28T00:00:00Z" sequence="2">AVAILABLE</Availability>
          <SpecificationLimitDataSet dataItemId="limits" timestamp="2026-12-28T00:00:00Z" sequence="9" count="2"><Entry key="upper">10</Entry><Entry key="lower">-10</Entry></SpecificationLimitDataSet>
          <ToolTable dataItemId="tools" timestamp="2026-12-28T00:00:00Z" sequence="10" count="1"><Entry key="T1"><Cell key="LENGTH">5.5</Cell><Cell key="DIAMETER">2</Cell></Entry></ToolTable>
        </Events>
      </ComponentStream>
    </DeviceStream>
  </Streams>
</MTConnectStreams>"#;

#[test]
fn a_probe_gives_devices_components_and_data_items() {
    let probe = parse_probe(PROBE).unwrap();
    assert_eq!(probe.instance_id, 17);
    assert_eq!(probe.devices.len(), 2);
    assert!(probe.devices[0].agent);
    let vmc = &probe.devices[1];
    assert_eq!((vmc.name.as_str(), vmc.agent), ("VMC", false));
    let ids: Vec<&str> = vmc.data_items.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["avail", "Xabs", "Xtravel", "limits"]);
    let x = &vmc.data_items[1];
    assert_eq!(x.label(), "Xact");
    assert_eq!(x.category, Category::Sample);
    assert_eq!(x.kind, "POSITION");
    assert_eq!(x.sub_type.as_deref(), Some("ACTUAL"));
    assert_eq!(x.units.as_deref(), Some("MILLIMETER"));
    assert_eq!(x.path, ["base", "X"]);
    // No name: the id stands in. A component with no name goes by its id.
    assert_eq!(vmc.data_items[2].label(), "Xtravel");
    assert_eq!(vmc.data_items[3].path, ["cont"]);
    assert_eq!(vmc.data_items[3].representation, "DATA_SET");
    assert!(vmc.data_items[0].path.is_empty());
}

#[test]
fn streams_give_observations_in_sequence() {
    let s = parse_streams(CURRENT).unwrap();
    assert_eq!(
        s.header,
        Header {
            instance_id: 17,
            next_sequence: 58,
            first_sequence: 1,
            last_sequence: 57
        }
    );
    let seqs: Vec<u64> = s.observations.iter().map(|o| o.sequence).collect();
    assert_eq!(seqs, [2, 3, 5, 9, 10, 40, 50, 57]);
    let by = |id: &str| {
        s.observations
            .iter()
            .find(|o| o.data_item_id == id)
            .unwrap()
    };
    let x = by("Xabs");
    assert_eq!((x.device.as_str(), x.element.as_str()), ("VMC", "Position"));
    assert_eq!(x.value, Value::Number(-430.14));
    assert_eq!(x.name.as_deref(), Some("Xact"));
    assert_eq!(by("pos").value, Value::Numbers(vec![1.0, 2.5, -3.0]));
    assert_eq!(by("temp").value, Value::Unavailable);
    assert_eq!(by("avail").value, Value::Text("AVAILABLE".into()));
    assert_eq!(by("avail").category, Category::Event);
    assert_eq!(
        by("limits").value,
        Value::Entries(vec![
            ("upper".into(), "10".into()),
            ("lower".into(), "-10".into())
        ])
    );
    assert_eq!(
        by("tools").value,
        Value::Entries(vec![
            ("T1.LENGTH".into(), "5.5".into()),
            ("T1.DIAMETER".into(), "2".into())
        ])
    );
    match &by("Xtravel").value {
        Value::Condition(c) => {
            assert_eq!(c.level, Level::Fault);
            assert_eq!(c.native_code.as_deref(), Some("2001"));
            assert_eq!(c.qualifier.as_deref(), Some("HIGH"));
            assert_eq!(c.text.as_deref(), Some("Over travel"));
        }
        other => panic!("{other:?}"),
    }
    match &by("Xload").value {
        Value::Condition(c) => assert_eq!((c.level, c.text.as_deref()), (Level::Normal, None)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_error_document_says_what_the_agent_refused() {
    let doc = r#"<MTConnectError xmlns="urn:mtconnect.org:MTConnectError:1.3"><Header instanceId="1"/><Errors><Error errorCode="OUT_OF_RANGE">'from' must be greater than 9</Error></Errors></MTConnectError>"#;
    let e = parse_streams(doc).unwrap_err();
    assert!(e.out_of_range(), "{e}");
    assert!(e.to_string().contains("greater than 9"), "{e}");
    assert!(parse_probe(CURRENT).is_err(), "streams are not a probe");
    assert!(parse_streams("not xml").is_err());
}

#[test]
fn components_nested_past_reason_are_refused() {
    let deep = |levels: usize| {
        let open = "<Components><Part id=\"p\">".repeat(levels);
        let close = "</Part></Components>".repeat(levels);
        PROBE
            .replace(
                "<Components>\n        <Axes",
                &format!("{open}<Components>\n        <Axes"),
            )
            .replace(
                "</Components>\n    </Device>",
                &format!("</Components>{close}\n    </Device>"),
            )
    };
    assert!(parse_probe(&deep(10)).is_ok());
    let why = parse_probe(&deep(200)).unwrap_err().to_string();
    assert!(why.contains("nested deeper"), "{why}");
}
