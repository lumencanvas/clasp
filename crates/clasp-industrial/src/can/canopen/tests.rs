use clasp_core::Value;

use super::eds::{Dictionary, Files};
use super::pdo::{self, Mapped, Tpdo};
use super::sdo::{Sdo, Step};
use super::source::{Source, What};
use super::value::{decode, encode, DataType};
use super::*;

const EDS: &str = "\
[DeviceInfo]
VendorName=Sim Works
ProductName=SIM-IO 8

[1000]
ParameterName=Device type
ObjectType=0x7
DataType=0x0007
AccessType=ro

[6000sub1]
ParameterName=Input 1
ObjectType=0x7
DataType=0x0005
AccessType=ro
PDOMapping=1

[6000]
ParameterName=Read input 8 bit
ObjectType=0x8
SubNumber=2

[6000sub0]
ParameterName=Number of entries
DataType=0x0005
AccessType=ro

[6041]
ParameterName=Statusword
ObjectType=0x7
DataType=0x0006
AccessType=ro
PDOMapping=1

[6401sub1]
ParameterName=Input 1
DataType=0x0003
AccessType=ro

[6401]
ParameterName=Read analog input 16 bit
ObjectType=0x8

[2000]
ParameterName=Board temperature
DataType=0x0010
AccessType=rw
";

#[test]
fn values_decode_little_endian() {
    assert_eq!(
        decode(&[0x34, 0x12], DataType::Uint(16)),
        Ok(Value::Int(0x1234))
    );
    assert_eq!(decode(&[0xFE, 0xFF], DataType::Int(16)), Ok(Value::Int(-2)));
    assert_eq!(
        decode(&[0xFF, 0xFF, 0xFF], DataType::Int(24)),
        Ok(Value::Int(-1))
    );
    assert_eq!(decode(&[0x01], DataType::Bool), Ok(Value::Bool(true)));
    assert_eq!(
        decode(&1.5f32.to_le_bytes(), DataType::Real32),
        Ok(Value::Float(1.5))
    );
    assert_eq!(
        decode(b"SIM\0\0", DataType::Text),
        Ok(Value::String("SIM".into()))
    );
    assert_eq!(
        decode(&[0xAB, 0x01], DataType::Bytes),
        Ok(Value::String("AB01".into()))
    );
    assert!(decode(&[1], DataType::Uint(32))
        .unwrap_err()
        .contains("1 bytes"));
    // An UNSIGNED64 past i64 is a float rather than a wrapped integer.
    assert_eq!(
        decode(&[0xFF; 8], DataType::Uint(64)),
        Ok(Value::Float(u64::MAX as f64))
    );
}

#[test]
fn values_encode_and_refuse_what_does_not_fit() {
    assert_eq!(
        encode(&Value::Int(0x1234), DataType::Uint(16)),
        Ok(vec![0x34, 0x12])
    );
    assert_eq!(
        encode(&Value::Int(-2), DataType::Int(16)),
        Ok(vec![0xFE, 0xFF])
    );
    assert_eq!(encode(&Value::Bool(true), DataType::Uint(8)), Ok(vec![1]));
    assert_eq!(encode(&Value::Float(3.0), DataType::Int(8)), Ok(vec![3]));
    assert!(encode(&Value::Int(256), DataType::Uint(8)).is_err());
    assert!(encode(&Value::Int(-1), DataType::Uint(16)).is_err());
    assert!(encode(&Value::Float(1.5), DataType::Int(16)).is_err());
    assert_eq!(
        encode(&Value::String("ab".into()), DataType::Text),
        Ok(b"ab".to_vec())
    );
    assert_eq!(
        encode(&Value::String("ab 01".into()), DataType::Bytes),
        Ok(vec![0xAB, 0x01])
    );
    assert_eq!(
        encode(&Value::Float(1.5), DataType::Real32),
        Ok(1.5f32.to_le_bytes().to_vec())
    );
}

#[test]
fn an_expedited_upload() {
    let (mut sdo, first) = Sdo::upload(0x6041, 0);
    assert_eq!(first, [0x40, 0x41, 0x60, 0, 0, 0, 0, 0]);
    // A late answer to another object is not this one's.
    assert_eq!(sdo.answer(&[0x4B, 0x00, 0x10, 0, 1, 2, 0, 0]), Step::Ignore);
    assert_eq!(
        sdo.answer(&[0x4B, 0x41, 0x60, 0, 0x37, 0x02, 0, 0]),
        Step::Uploaded(vec![0x37, 0x02])
    );
}

#[test]
fn a_segmented_upload_toggles() {
    let (mut sdo, _) = Sdo::upload(0x1008, 0);
    assert_eq!(
        sdo.answer(&[0x41, 0x08, 0x10, 0, 10, 0, 0, 0]),
        Step::Send([0x60, 0, 0, 0, 0, 0, 0, 0])
    );
    assert_eq!(
        sdo.answer(&[0x00, b'S', b'I', b'M', b'-', b'I', b'O', b' ']),
        Step::Send([0x70, 0, 0, 0, 0, 0, 0, 0])
    );
    // Last, 3 bytes: 4 hold no data.
    assert_eq!(
        sdo.answer(&[0x10 | (4 << 1) | 1, b'8', b'!', b'!', 0, 0, 0, 0]),
        Step::Uploaded(b"SIM-IO 8!!".to_vec())
    );
    let (mut sdo, _) = Sdo::upload(0x1008, 0);
    sdo.answer(&[0x41, 0x08, 0x10, 0, 10, 0, 0, 0]);
    // The toggle bit set on the first segment.
    match sdo.answer(&[0x10, 1, 2, 3, 4, 5, 6, 7]) {
        Step::Failed { abort, .. } => assert_eq!(abort, Some(0x0503_0000)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn downloads_expedited_and_segmented() {
    let (mut sdo, first) = Sdo::download(0x6200, 1, vec![0x55]);
    assert_eq!(first, [0x2F, 0x00, 0x62, 1, 0x55, 0, 0, 0]);
    assert_eq!(
        sdo.answer(&[0x60, 0x00, 0x62, 1, 0, 0, 0, 0]),
        Step::Downloaded
    );
    let (mut sdo, first) = Sdo::download(0x2002, 0, b"Pump room 2".to_vec());
    assert_eq!(first, [0x21, 0x02, 0x20, 0, 11, 0, 0, 0]);
    assert_eq!(
        sdo.answer(&[0x60, 0x02, 0x20, 0, 0, 0, 0, 0]),
        Step::Send([0x00, b'P', b'u', b'm', b'p', b' ', b'r', b'o'])
    );
    assert_eq!(
        sdo.answer(&[0x20, 0, 0, 0, 0, 0, 0, 0]),
        Step::Send([0x10 | (3 << 1) | 1, b'o', b'm', b' ', b'2', 0, 0, 0])
    );
    assert_eq!(sdo.answer(&[0x30, 0, 0, 0, 0, 0, 0, 0]), Step::Downloaded);
}

#[test]
fn an_abort_says_why() {
    let (mut sdo, _) = Sdo::download(0x6041, 0, vec![1, 0]);
    match sdo.answer(&[0x80, 0x41, 0x60, 0, 0x02, 0x00, 0x01, 0x06]) {
        Step::Failed { why, code, abort } => {
            assert!(why.contains("read only"), "{why}");
            assert_eq!(code, Some(0x0601_0002));
            assert_eq!(abort, None);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_eds_file_names_its_objects() {
    let dict = Dictionary::parse(EDS).unwrap();
    assert_eq!(dict.product.as_deref(), Some("SIM-IO 8"));
    let input = &dict.entries[&(0x6000, 1)];
    // Its parent's section comes after it.
    assert_eq!(input.full_name(), "Read input 8 bit Input 1");
    assert_eq!(input.data_type, Some(DataType::Uint(8)));
    assert!(input.read && !input.write && input.pdo);
    assert_eq!(
        dict.entries[&(0x2000, 0)].data_type,
        Some(DataType::Int(24))
    );
    assert!(!dict.entries.contains_key(&(0x6000, 0xFF)));
    assert_eq!(dict.named("statusword"), Ok(Some((0x6041, 0))));
    assert_eq!(
        dict.named("Read input 8 bit / Input 1"),
        Ok(Some((0x6000, 1)))
    );
    // Two subindexes are named Input 1.
    assert!(dict
        .named("Input 1")
        .unwrap_err()
        .contains("give the index"));
    assert_eq!(dict.named("Speed"), Ok(None));
    assert!(Dictionary::parse("hello").is_err());
}

#[test]
fn sources_by_index_and_by_name() {
    let none = Files::default();
    let parse = |text: &str| Source::parse(text, &none);
    assert_eq!(
        parse("5 6041").unwrap().what,
        What::Object {
            index: 0x6041,
            sub: 0
        }
    );
    for text in ["5 6000.1", "5 0x6000:1", "5 6000sub1"] {
        assert_eq!(
            parse(text).unwrap().what,
            What::Object {
                index: 0x6000,
                sub: 1
            },
            "{text}"
        );
    }
    assert_eq!(
        parse("5 1A00sub1A").unwrap().what,
        What::Object {
            index: 0x1A00,
            sub: 0x1A
        }
    );
    let s = parse("0x7F 6064 sdo").unwrap();
    assert_eq!((s.node, s.sdo), (127, true));
    assert_eq!(s.to_string(), "127 6064 sdo");
    assert_eq!(parse("5 state").unwrap().what, What::State);
    assert_eq!(parse("5 EMCY").unwrap().what, What::Emcy);
    assert!(parse("0 6041").unwrap_err().contains("1 to 127"));
    assert!(parse("128 6041").is_err());
    assert!(parse("6041").is_err());
    assert!(parse("5 Statusword").unwrap_err().contains("EDS"));
    assert!(parse("5 state sdo").is_err());
    let files = Files {
        by_node: [(5, std::sync::Arc::new(Dictionary::parse(EDS).unwrap()))].into(),
        ..Files::default()
    };
    assert_eq!(
        Source::parse("5 Statusword", &files).unwrap().what,
        What::Object {
            index: 0x6041,
            sub: 0
        }
    );
    // Node 6 has no EDS file.
    assert!(Source::parse("6 Statusword", &files).is_err());
}

#[test]
fn pdo_mappings_and_their_bits() {
    let tpdo = Tpdo::from_parameters(
        0x40000185,
        &[0x6000_0108, 0x0005_0008, 0x6401_0110, 0x6401_0210],
    )
    .unwrap();
    assert_eq!(tpdo.cob, 0x185);
    // The dummy entry takes 8 bits and maps nothing.
    assert_eq!(
        tpdo.objects,
        vec![
            Mapped {
                index: 0x6000,
                sub: 1,
                offset: 0,
                bits: 8
            },
            Mapped {
                index: 0x6401,
                sub: 1,
                offset: 16,
                bits: 16
            },
            Mapped {
                index: 0x6401,
                sub: 2,
                offset: 32,
                bits: 16
            },
        ]
    );
    let data = [0x55, 0x00, 0xD7, 0x00, 0xFE, 0xFF];
    assert_eq!(pdo::take(&data, &tpdo.objects[1]), Some(vec![0xD7, 0x00]));
    assert_eq!(pdo::take(&data, &tpdo.objects[2]), Some(vec![0xFE, 0xFF]));
    assert_eq!(pdo::take(&data[..4], &tpdo.objects[2]), None);
    let bit = Mapped {
        index: 0x6000,
        sub: 1,
        offset: 3,
        bits: 1,
    };
    assert_eq!(pdo::take(&[0x08], &bit), Some(vec![1]));
    // Not in use, 29 bits, or too long for a frame.
    assert_eq!(Tpdo::from_parameters(0x8000_0185, &[0x6000_0108]), None);
    assert_eq!(Tpdo::from_parameters(0x2000_0185, &[0x6000_0108]), None);
    assert_eq!(
        Tpdo::from_parameters(0x185, &[0x6064_0040, 0x6041_0010]),
        None
    );
    assert_eq!(pdo_type(Some(DataType::Int(32)), 16), DataType::Int(16));
    assert_eq!(pdo_type(None, 1), DataType::Bool);
}

#[test]
fn emergencies_and_states() {
    let Some(Value::Map(map)) = nmt::emergency(&[0x10, 0x42, 0x09, 1, 2, 3, 4, 5]) else {
        panic!("not a map");
    };
    assert_eq!(map["code"], Value::Int(0x4210));
    assert_eq!(map["register"], Value::Int(9));
    assert_eq!(map["data"], Value::String("0102030405".into()));
    assert_eq!(map["text"], Value::String("temperature".into()));
    assert_eq!(map["active"], Value::Bool(true));
    assert_eq!(nmt::state_name(0x05), "operational");
    assert_eq!(nmt::state_name(0x85), "operational");
    assert_eq!(
        point::nmt_command(&Value::String("Pre-operational".into())),
        Ok(0x80)
    );
    assert_eq!(point::nmt_command(&Value::String("start".into())), Ok(0x01));
    assert!(point::nmt_command(&Value::Int(1)).is_err());
}

#[test]
fn settings_take_eds_files_by_node() {
    let s = Settings::from_options("tcp://127.0.0.1:4004", &serde_json::json!({})).unwrap();
    assert_eq!(s.link.bitrate, 125_000);
    assert!(s.eds.is_empty() && s.pdo && !s.start && s.sync.is_none());
    let s = Settings::from_options(
        "tcp://127.0.0.1:4004",
        &serde_json::json!({"eds": {"5": EDS, "*": EDS}, "sync_ms": 100, "bitrate": 250000}),
    )
    .unwrap();
    assert!(s.eds.of(5).is_some() && s.eds.of(9).is_some());
    assert_eq!(s.link.bitrate, 250_000);
    assert!(
        s.describe().starts_with("canopen slcan tcp://"),
        "{}",
        s.describe()
    );
    assert!(Settings::from_options("can0", &serde_json::json!({"eds": {"200": EDS}})).is_err());
    assert!(Settings::from_options("can0", &serde_json::json!({"eds": "nothing"})).is_err());
}
