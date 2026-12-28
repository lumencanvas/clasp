use crate::*;

fn round(message: &NetworkMessage) -> NetworkMessage {
    let bytes = message.encode().expect("encodes");
    let back = NetworkMessage::decode(&bytes).expect("decodes");
    assert_eq!(&back, message);
    // Every shorter cut reads as an error, never a panic.
    for n in 0..bytes.len() {
        let _ = NetworkMessage::decode(&bytes[..n]);
    }
    back
}

fn full(
    writer_id: u16,
    encoding: FieldEncoding,
    kind: MessageKind,
    fields: Fields,
) -> DataSetMessage {
    DataSetMessage {
        writer_id: Some(writer_id),
        valid: true,
        encoding,
        kind,
        sequence: Some(7),
        timestamp: Some(DateTime::from_unix_micros(1_766_916_930_250_000)),
        picoseconds: Some(12),
        status: Some(StatusCode(0x4090_0000)),
        major_version: Some(3),
        minor_version: Some(4),
        fields,
    }
}

#[test]
fn every_header_and_encoding() {
    let values = vec![
        Variant::Boolean(true),
        Variant::Int32(-5),
        Variant::Double(21.5),
        Variant::String("pump".into()),
        Variant::Array(Array {
            element: BuiltinType::UInt16,
            values: vec![
                Variant::UInt16(1),
                Variant::UInt16(2),
                Variant::UInt16(3),
                Variant::UInt16(4),
            ],
            dimensions: vec![2, 2],
        }),
        Variant::LocalizedText(LocalizedText::new("on")),
        Variant::NodeId(NodeId::numeric(2, 1000)),
        Variant::Guid(Guid::parse("aabbccdd-1122-3344-5566-778899aabbcc").unwrap()),
        Variant::Empty,
    ];
    let data_values = vec![
        DataValue {
            value: Variant::Float(1.5),
            status: Some(StatusCode(0x808C_0000)),
            source_timestamp: Some(DateTime(133_000_000_000_000_000)),
            source_picoseconds: Some(1),
            server_timestamp: Some(DateTime(133_000_000_000_000_001)),
            server_picoseconds: Some(2),
        },
        DataValue::of(Variant::Int64(i64::MIN)),
    ];
    let messages = vec![
        full(
            1,
            FieldEncoding::Variant,
            MessageKind::KeyFrame,
            Fields::Values(values.into_iter().map(DataValue::of).collect()),
        ),
        full(
            2,
            FieldEncoding::DataValue,
            MessageKind::KeyFrame,
            Fields::Values(data_values.clone()),
        ),
        full(
            3,
            FieldEncoding::DataValue,
            MessageKind::DeltaFrame,
            Fields::Changes(vec![(4, data_values[0].clone())]),
        ),
        full(
            4,
            FieldEncoding::Variant,
            MessageKind::Event,
            Fields::Values(vec![DataValue::of(Variant::String("alarm".into()))]),
        ),
        full(
            5,
            FieldEncoding::Variant,
            MessageKind::KeepAlive,
            Fields::None,
        ),
        full(
            6,
            FieldEncoding::RawData,
            MessageKind::KeyFrame,
            Fields::Raw(vec![1, 2, 3]),
        ),
    ];
    let message = NetworkMessage {
        publisher_id: Some(PublisherId::String("urn:plant:press".into())),
        dataset_class_id: Some(Guid::parse("00000001-0002-0003-0000-000000000000").unwrap()),
        group: Some(GroupHeader {
            writer_group_id: Some(100),
            group_version: Some(77),
            network_message_number: Some(1),
            sequence_number: Some(65535),
        }),
        payload_header: true,
        timestamp: Some(DateTime(133_000_000_000_000_000)),
        picoseconds: Some(9),
        promoted_fields: vec![Variant::Int32(7), Variant::String("x".into())],
        security: None,
        body: Body::DataSets(messages),
    };
    round(&message);
    for id in [
        PublisherId::Byte(9),
        PublisherId::UInt16(2234),
        PublisherId::UInt32(70000),
        PublisherId::UInt64(1 << 40),
    ] {
        round(&NetworkMessage::data(
            id,
            1,
            vec![DataSetMessage::key_frame(5, vec![Variant::Byte(3)])],
        ));
    }
}

#[test]
fn without_payload_header_or_publisher() {
    let mut message = NetworkMessage::data(
        PublisherId::UInt16(1),
        1,
        vec![DataSetMessage::key_frame(9, vec![Variant::Int16(-2)])],
    );
    message.payload_header = false;
    message.publisher_id = None;
    message.group = None;
    let bytes = message.encode().unwrap();
    assert_eq!(bytes[0], 0x01, "only the version");
    let back = NetworkMessage::decode(&bytes).unwrap();
    let Body::DataSets(sets) = back.body else {
        panic!()
    };
    assert_eq!(sets[0].writer_id, None);
    assert_eq!(
        sets[0].fields,
        Fields::Values(vec![DataValue::of(Variant::Int16(-2))])
    );
}

fn meta() -> DataSetMetaData {
    let mut name = FieldMetaData::scalar("name", BuiltinType::String);
    name.max_string_length = 8;
    let mut grid = FieldMetaData::scalar("grid", BuiltinType::Int16);
    grid.value_rank = 2;
    grid.array_dimensions = vec![2, 3];
    DataSetMetaData {
        name: "Press".into(),
        fields: vec![
            FieldMetaData::scalar("on", BuiltinType::Boolean),
            FieldMetaData::scalar("count", BuiltinType::UInt32),
            name,
            grid,
            FieldMetaData::scalar("temp", BuiltinType::Double),
        ],
        version: ConfigurationVersion { major: 1, minor: 2 },
        ..DataSetMetaData::default()
    }
}

#[test]
fn raw_data_by_metadata() {
    let meta = meta();
    let grid = Variant::Array(Array {
        element: BuiltinType::Int16,
        values: (0..6).map(Variant::Int16).collect(),
        dimensions: vec![2, 3],
    });
    let values = vec![
        Variant::Boolean(true),
        Variant::UInt32(42),
        Variant::String("ok".into()),
        grid,
        Variant::Double(-1.25),
    ];
    let raw = raw_fields(&values, &meta).unwrap();
    // bool 1, uint32 4, string 4 + 2 padded to 8, two dims 8, six int16 12, double 8.
    assert_eq!(raw.len(), 1 + 4 + 4 + 8 + 8 + 12 + 8);
    let message = full(
        1,
        FieldEncoding::RawData,
        MessageKind::KeyFrame,
        Fields::Raw(raw),
    );
    let read: Vec<Variant> = message
        .values(&meta)
        .unwrap()
        .into_iter()
        .map(|d| d.value)
        .collect();
    assert_eq!(read, values);
    // A string over its length, and too few bytes, are refused.
    let long = vec![
        Variant::Boolean(true),
        Variant::UInt32(1),
        Variant::String("far too long".into()),
        Variant::Array(Array {
            element: BuiltinType::Int16,
            values: vec![],
            dimensions: vec![0, 0],
        }),
        Variant::Double(0.0),
    ];
    assert!(raw_fields(&long, &meta).is_err());
    let short = full(
        1,
        FieldEncoding::RawData,
        MessageKind::KeyFrame,
        Fields::Raw(vec![1, 0]),
    );
    assert!(short.values(&meta).is_err());
    // A structure cannot be read raw.
    let mut structure = meta.clone();
    structure.fields[0].builtin = BuiltinType::ExtensionObject.id();
    let message = full(
        1,
        FieldEncoding::RawData,
        MessageKind::KeyFrame,
        Fields::Raw(vec![0; 64]),
    );
    assert!(matches!(
        message.values(&structure),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn discovery_both_ways() {
    let mut meta = meta();
    meta.fields[4].properties.push((
        QualifiedName {
            namespace: 0,
            name: "EngineeringUnits".into(),
        },
        Variant::ExtensionObject(ExtensionObject {
            type_id: NodeId::numeric(0, 889),
            body: ExtensionBody::Binary(eu_information("°C")),
        }),
    ));
    meta.types.enumerations.push(EnumDescription {
        data_type_id: NodeId::numeric(2, 3001),
        name: QualifiedName {
            namespace: 2,
            name: "Mode".into(),
        },
        fields: vec![EnumField {
            value: 1,
            name: "Auto".into(),
            ..EnumField::default()
        }],
        builtin: 6,
    });
    meta.types.structures.push(StructureDescription {
        data_type_id: NodeId::numeric(2, 3002),
        fields: vec![StructureField {
            name: "x".into(),
            value_rank: -1,
            ..StructureField::default()
        }],
        ..StructureDescription::default()
    });
    let response = NetworkMessage {
        body: Body::DiscoveryResponse(DiscoveryResponse::MetaData {
            sequence: 3,
            writer_id: 62541,
            metadata: Box::new(meta.clone()),
            status: StatusCode::GOOD,
        }),
        ..DiscoveryRequest::metadata(vec![]).into_message()
    };
    let response = NetworkMessage {
        publisher_id: Some(PublisherId::UInt16(2234)),
        ..response
    };
    let back = round(&response);
    let Body::DiscoveryResponse(DiscoveryResponse::MetaData { metadata, .. }) = back.body else {
        panic!()
    };
    assert_eq!(metadata.fields[4].unit().as_deref(), Some("°C"));
    round(&DiscoveryRequest::metadata(vec![1, 62541]).into_message());
}

fn eu_information(display: &str) -> Vec<u8> {
    let mut w = crate::binary::Writer::new();
    w.string("http://www.opcfoundation.org/UA/units/un/cefact")
        .unwrap();
    w.i32(4408652);
    LocalizedText::new(display).write(&mut w).unwrap();
    LocalizedText::new("degree Celsius").write(&mut w).unwrap();
    w.out
}

#[test]
fn hostile_lengths_are_refused_before_allocating() {
    // A key frame of one Variant array claiming two billion elements.
    let mut bytes = vec![0x01, 0x01, 0x01, 0x00, 0x86];
    bytes.extend(i32::MAX.to_le_bytes());
    assert!(matches!(
        NetworkMessage::decode(&bytes),
        Err(Error::Invalid(_))
    ));
    // A field count larger than the message.
    let bytes = [0x01, 0x01, 0xFF, 0xFF];
    assert!(NetworkMessage::decode(&bytes).is_err());
    // Variants nested past the limit.
    let mut bytes = vec![0x01, 0x01, 0x01, 0x00];
    for _ in 0..40 {
        bytes.extend([0x17, 0x01]);
    }
    bytes.push(0x00);
    assert!(NetworkMessage::decode(&bytes).is_err());
    // Version 0 and an empty datagram.
    assert!(matches!(
        NetworkMessage::decode(&[0x40, 0x0a]),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        NetworkMessage::decode(&[]),
        Err(Error::Truncated(_))
    ));
}

#[test]
fn random_bytes_never_panic() {
    let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..20_000 {
        let len = (next() % 96) as usize;
        let mut bytes: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        if let Some(first) = bytes.first_mut() {
            // Mostly well formed version bytes, so the reading goes deep.
            *first = (*first & 0xF0) | 1;
        }
        let _ = NetworkMessage::decode(&bytes);
    }
}

#[test]
fn secured_and_chunked_stop_at_the_header() {
    // Version 1 with a publisher and extended flags; security on.
    let mut bytes = vec![0x91, 0x11, 0x05, 0x00, 0x03];
    bytes.extend(7u32.to_le_bytes());
    bytes.push(4);
    bytes.extend([1, 2, 3, 4]);
    bytes.extend([0xAA; 20]);
    let message = NetworkMessage::decode(&bytes).unwrap();
    assert_eq!(message.body, Body::Secured);
    let security = message.security.unwrap();
    assert!(security.signed && security.encrypted);
    assert_eq!(security.token_id, 7);
    // A chunk.
    let bytes = [0x81, 0x80, 0x01, 0x00, 0x00];
    assert_eq!(NetworkMessage::decode(&bytes).unwrap().body, Body::Chunk);
}
