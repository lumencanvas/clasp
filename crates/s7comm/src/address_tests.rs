use super::*;

fn at(area: Area, start: u32, bit: Option<u8>, size: Size) -> Address {
    Address {
        area,
        start,
        bit,
        size,
    }
}

#[test]
fn data_block_places_as_step7_writes_them() {
    let db1 = Area::DataBlock(1);
    assert_eq!(
        Address::parse("DB1.DBX0.3"),
        Ok(at(db1, 0, Some(3), Size::Bit))
    );
    assert_eq!(Address::parse("DB1.DBB2"), Ok(at(db1, 2, None, Size::Byte)));
    assert_eq!(Address::parse("db1.dbw4"), Ok(at(db1, 4, None, Size::Word)));
    assert_eq!(
        Address::parse(" %DB12.DBD8 "),
        Ok(at(Area::DataBlock(12), 8, None, Size::DWord))
    );
    assert!(Address::parse("DB0.DBW0").is_err(), "no DB 0");
    assert!(Address::parse("DB1").is_err());
    assert!(Address::parse("DB1.W4").is_err());
    assert!(
        Address::parse("DB1.DBX0").is_err(),
        "a bit needs its number"
    );
    assert!(Address::parse("DB1.DBX0.8").is_err());
    assert!(Address::parse("DB1.DBW4.1").is_err());
}

#[test]
fn inputs_outputs_and_flags_in_english_or_german() {
    assert_eq!(
        Address::parse("M0.1"),
        Ok(at(Area::Flags, 0, Some(1), Size::Bit))
    );
    assert_eq!(
        Address::parse("MX3.7"),
        Ok(at(Area::Flags, 3, Some(7), Size::Bit))
    );
    assert_eq!(
        Address::parse("MW10"),
        Ok(at(Area::Flags, 10, None, Size::Word))
    );
    assert_eq!(
        Address::parse("%MD20"),
        Ok(at(Area::Flags, 20, None, Size::DWord))
    );
    assert_eq!(Address::parse("I0.0"), Address::parse("E0.0"));
    assert_eq!(
        Address::parse("IB2"),
        Ok(at(Area::Inputs, 2, None, Size::Byte))
    );
    assert_eq!(Address::parse("QW4"), Address::parse("AW4"));
    assert_eq!(
        Address::parse("Q1.2"),
        Ok(at(Area::Outputs, 1, Some(2), Size::Bit))
    );
    assert!(Address::parse("M").is_err());
    assert!(Address::parse("MK1").is_err());
    assert!(Address::parse("").is_err());
}

#[test]
fn peripheral_io_timers_and_counters() {
    assert_eq!(
        Address::parse("PIW256"),
        Ok(at(Area::PeripheralInputs, 256, None, Size::Word))
    );
    assert_eq!(Address::parse("PEW256"), Address::parse("PIW256"));
    assert_eq!(Address::parse("PQB4"), Address::parse("PAB4"));
    assert_eq!(
        Address::parse("PQB4").unwrap().area,
        Area::PeripheralOutputs
    );
    assert!(Address::parse("PI0.0").is_err(), "no peripheral bits");
    assert_eq!(
        Address::parse("T5"),
        Ok(at(Area::Timers, 5, None, Size::Element))
    );
    assert_eq!(Address::parse("C3"), Address::parse("Z3"));
    assert!(Address::parse("T70000").is_err());
}

#[test]
fn offsets_stay_within_what_an_item_can_name() {
    assert!(Address::parse("MB2097151").is_ok());
    assert!(Address::parse("MB2097152").is_err());
    assert!(
        Address::parse("MW2097151").is_err(),
        "its second byte is past it"
    );
}

#[test]
fn a_name_that_is_not_ascii_is_refused_not_a_panic() {
    for text in ["é1", "ÄW0", "P€W0", "M\u{1F600}"] {
        assert!(Address::parse(text).is_err(), "{text}");
    }
}
