//! Messages written by other implementations: open62541's publisher (from
//! its decryption test, the message before encryption) and the OPC
//! Foundation's .NET stack (its fuzzing corpus), read and written back
//! byte for byte; and JSON in the forms publishers send.

use opcua_pubsub::{
    Body, BuiltinType, DataSetMetaData, FieldEncoding, FieldMetaData, Fields, Guid, MessageKind,
    NetworkMessage, PublisherId, StatusCode, Variant,
};

fn hex(text: &str) -> Vec<u8> {
    let text: String = text.split_whitespace().collect();
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn open62541_publisher() {
    let bytes = hex(
        "f101ba08016400014df4 e110 1054c2949f3ad701 b4205f69 841e5f69 0100 0d 7657c2949f3ad701",
    );
    let m = NetworkMessage::decode(&bytes).unwrap();
    assert_eq!(m.publisher_id, Some(PublisherId::UInt16(2234)));
    assert_eq!(m.writer_group_id(), Some(100));
    let Body::DataSets(sets) = &m.body else {
        panic!()
    };
    let set = &sets[0];
    assert_eq!(set.writer_id, Some(62541));
    assert_eq!(set.kind, MessageKind::KeyFrame);
    assert_eq!(set.encoding, FieldEncoding::Variant);
    assert_eq!(set.major_version, Some(0x695f_20b4));
    assert_eq!(set.minor_version, Some(0x695f_1e84));
    assert!(set
        .timestamp
        .unwrap()
        .to_rfc3339()
        .unwrap()
        .starts_with("2021-"));
    let Fields::Values(values) = &set.fields else {
        panic!()
    };
    assert!(matches!(values[0].value, Variant::DateTime(_)));
    assert_eq!(m.encode().unwrap(), bytes);
}

const DOTNET_HEADER: &str =
    "f129 2c01 ddccbbaa 2211 4433 5566778899aabbcc 09 0100 2a00 01 0100 00a0de7dbefcdc01";

fn dotnet_check(m: &NetworkMessage) {
    assert_eq!(m.publisher_id, Some(PublisherId::UInt16(300)));
    assert_eq!(
        m.dataset_class_id,
        Guid::parse("aabbccdd-1122-3344-5566-778899aabbcc")
    );
    let group = m.group.unwrap();
    assert_eq!(
        (group.writer_group_id, group.sequence_number),
        (Some(1), Some(42))
    );
    assert!(m.timestamp.is_some());
}

fn dotnet_values() -> Vec<Variant> {
    vec![
        Variant::Boolean(true),
        Variant::Int32(42),
        Variant::Double(21.5),
        Variant::String("pubsub".into()),
    ]
}

#[test]
fn dotnet_variant_key_frame() {
    let bytes = hex(&format!(
        "{DOTNET_HEADER} e910 2a00 00a0de7dbefcdc01 01000000 02000000 0400 0101 062a000000 \
         0b0000000000803540 0c06000000707562737562"
    ));
    let m = NetworkMessage::decode(&bytes).unwrap();
    dotnet_check(&m);
    let Body::DataSets(sets) = &m.body else {
        panic!()
    };
    assert_eq!(sets[0].sequence, Some(42));
    assert_eq!(
        (sets[0].major_version, sets[0].minor_version),
        (Some(1), Some(2))
    );
    let values: Vec<Variant> = sets[0]
        .values(&DataSetMetaData::default())
        .unwrap()
        .into_iter()
        .map(|d| d.value)
        .collect();
    assert_eq!(values, dotnet_values());
    assert_eq!(m.encode().unwrap(), bytes);
}

#[test]
fn dotnet_raw_key_frame() {
    let bytes = hex(&format!(
        "{DOTNET_HEADER} eb10 2a00 00a0de7dbefcdc01 01000000 02000000 01 2a000000 \
         0000000000803540 06000000707562737562"
    ));
    let m = NetworkMessage::decode(&bytes).unwrap();
    dotnet_check(&m);
    let Body::DataSets(sets) = &m.body else {
        panic!()
    };
    assert_eq!(sets[0].encoding, FieldEncoding::RawData);
    let meta = DataSetMetaData {
        fields: vec![
            FieldMetaData::scalar("Bool", BuiltinType::Boolean),
            FieldMetaData::scalar("Int", BuiltinType::Int32),
            FieldMetaData::scalar("Double", BuiltinType::Double),
            FieldMetaData::scalar("Text", BuiltinType::String),
        ],
        ..DataSetMetaData::default()
    };
    let values: Vec<Variant> = sets[0]
        .values(&meta)
        .unwrap()
        .into_iter()
        .map(|d| d.value)
        .collect();
    assert_eq!(values, dotnet_values());
    assert_eq!(m.encode().unwrap(), bytes);
}

#[test]
fn dotnet_data_value_key_frame() {
    let times = "00a0de7dbefcdc01 0a00 8036777ebefcdc01 1400";
    let bytes = hex(&format!(
        "{DOTNET_HEADER} ed10 2a00 00a0de7dbefcdc01 01000000 02000000 0400 \
         3d 0101 {times} 3f 062a000000 00000040 {times} 3d 0b0000000000803540 {times} \
         3d 0c06000000707562737562 {times}"
    ));
    let m = NetworkMessage::decode(&bytes).unwrap();
    dotnet_check(&m);
    let Body::DataSets(sets) = &m.body else {
        panic!()
    };
    let Fields::Values(values) = &sets[0].fields else {
        panic!()
    };
    let plain: Vec<Variant> = values.iter().map(|d| d.value.clone()).collect();
    assert_eq!(plain, dotnet_values());
    assert_eq!(values[1].status, Some(StatusCode(0x4000_0000)));
    assert!(values[1].status().is_uncertain());
    assert_eq!(values[0].source_picoseconds, Some(10));
    assert_eq!(values[0].server_picoseconds, Some(20));
    assert_eq!(m.encode().unwrap(), bytes);
}

#[test]
fn dotnet_truncated_seed() {
    // Its fuzzing seed: version 0, a payload header of ten writers, no ids.
    assert!(NetworkMessage::decode(&hex("400a")).is_err());
}

#[cfg(feature = "json")]
mod json {
    use super::*;
    use opcua_pubsub::json::{decode, JsonMessage};
    use opcua_pubsub::DateTime;
    use serde_json::json;

    fn data(text: &str) -> opcua_pubsub::json::JsonNetworkMessage {
        match decode(text.as_bytes()).unwrap().remove(0) {
            JsonMessage::Data(d) => d,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn reversible_of_each_version() {
        let m = data(
            r#"{"MessageId":"m1","MessageType":"ua-data","PublisherId":"MQTT-Plant",
               "Messages":[{"DataSetWriterId":62541,"SequenceNumber":4711,
               "MetaDataVersion":{"MajorVersion":47,"MinorVersion":2},
               "Timestamp":"2026-12-28T10:00:00.5Z",
               "Payload":{"Speed":{"UaType":5,"Value":42},"Run":{"Type":1,"Body":true}}}]}"#,
        );
        assert_eq!(m.publisher_id.as_deref(), Some("MQTT-Plant"));
        let set = &m.messages[0];
        assert_eq!((set.writer_id, set.sequence), (Some(62541), Some(4711)));
        assert_eq!((set.major_version, set.minor_version), (Some(47), Some(2)));
        assert_eq!(
            set.timestamp,
            DateTime::parse_rfc3339("2026-12-28T10:00:00.5Z")
        );
        // Fields come in the order of serde_json's map: by name, unless
        // its preserve_order feature is on.
        let f = |name: &str| set.fields.iter().find(|f| f.name == name).unwrap();
        assert_eq!(
            (f("Speed").value.clone(), f("Speed").ua_type),
            (json!(42), Some(5))
        );
        assert_eq!(
            (f("Run").value.clone(), f("Run").ua_type),
            (json!(true), Some(1))
        );
    }

    #[test]
    fn data_values_and_plain_values() {
        let m = data(
            r#"{"MessageType":"ua-data","Messages":{"DataSetWriterId":"7","Status":{"Code":1073741824},
               "Payload":{
                 "A":{"Value":42,"Status":{"Code":2147483648},"SourceTimestamp":"2026-10-10T17:12:50.831Z"},
                 "B":{"Status":2147483648},
                 "C":{"Value":null},
                 "D":{"UaType":6,"Value":42,"StatusCode":{"Code":1083179008}},
                 "E":{"Value":{"Type":11,"Body":1.5}},
                 "F":{"x":1,"y":2},
                 "G":3.25,
                 "H":{}}}}"#,
        );
        let set = &m.messages[0];
        assert_eq!(set.writer_id, Some(7));
        assert!(set.status.unwrap().is_uncertain());
        let f = |name: &str| set.fields.iter().find(|f| f.name == name).unwrap();
        assert_eq!(f("A").value, json!(42));
        assert!(f("A").status.unwrap().is_bad());
        assert!(f("A").source_timestamp.is_some());
        assert_eq!(
            (f("B").value.clone(), f("B").status),
            (json!(null), Some(StatusCode(0x8000_0000)))
        );
        assert_eq!(f("C").value, json!(null));
        assert_eq!(
            f("D").status.unwrap().name(),
            Some("UncertainLastUsableValue")
        );
        assert_eq!(
            (f("E").value.clone(), f("E").ua_type),
            (json!(1.5), Some(11))
        );
        assert_eq!(f("F").value, json!({"x": 1, "y": 2}));
        assert_eq!(f("G").value, json!(3.25));
        assert_eq!(f("H").value, json!(null));
    }

    #[test]
    fn messages_alone_and_in_arrays() {
        let all = decode(
            br#"[{"DataSetWriterId":1,"PublisherId":"edge","Payload":{"t":1}},
                 {"MessageType":"ua-data","Messages":[{"DataSetWriterId":2,"MessageType":"ua-keepalive"}]},
                 {"MessageType":"ua-status","PublisherId":"edge","Status":1}]"#,
        )
        .unwrap();
        let JsonMessage::Data(alone) = &all[0] else {
            panic!()
        };
        assert_eq!(alone.publisher_id.as_deref(), Some("edge"));
        let JsonMessage::Data(keep) = &all[1] else {
            panic!()
        };
        assert_eq!(keep.messages[0].kind, MessageKind::KeepAlive);
        assert_eq!(all[2], JsonMessage::Other("ua-status".into()));
        assert!(decode(b"[1]").is_err());
        assert!(decode(b"not json").is_err());
        assert!(decode(br#"{"Hello":1}"#).is_err());
    }

    #[test]
    fn metadata_with_units() {
        let all = decode(
            r#"{"MessageId":"m","MessageType":"ua-metadata","PublisherId":"edge","DataSetWriterId":3,
                 "MetaData":{"Name":"Boiler","Fields":[
                   {"Name":"Temp","BuiltInType":11,"ValueRank":-1,"Properties":[
                     {"Key":{"Name":"EngineeringUnits"},"Value":{"UaType":22,"Value":{"UaTypeId":"i=887",
                       "UaBody":{"UnitId":4408652,"DisplayName":{"Text":"°C"}}}}}]},
                   {"Name":"Run","BuiltInType":1}],
                 "ConfigurationVersion":{"MajorVersion":5,"MinorVersion":6}}}"#
            .as_bytes(),
        )
        .unwrap();
        let JsonMessage::MetaData(meta) = &all[0] else {
            panic!()
        };
        assert_eq!(meta.writer_id, Some(3));
        assert_eq!(meta.metadata.name, "Boiler");
        assert_eq!(meta.metadata.fields[0].builtin, 11);
        assert_eq!(meta.units, vec![Some("°C".to_string()), None]);
        assert_eq!(meta.metadata.version.major, 5);
    }

    #[test]
    fn written_json_reads_back() {
        let m = data(
            r#"{"MessageType":"ua-data","PublisherId":"p","Messages":[{"DataSetWriterId":1,"SequenceNumber":2,"Payload":{"a":{"Value":1,"StatusCode":{"Code":2155085824}}}}]}"#,
        );
        let again = data(&m.to_json().to_string());
        assert_eq!(again.messages[0].fields, m.messages[0].fields);
        assert_eq!(again.publisher_id, m.publisher_id);
    }
}
