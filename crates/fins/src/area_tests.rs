use super::*;

fn at(text: &str) -> Address {
    Address::parse(text).unwrap_or_else(|e| panic!("{text}: {e}"))
}

#[test]
fn addresses_read_as_cx_programmer_writes_them() {
    assert_eq!(
        at("D100"),
        Address {
            area: Area::Dm,
            word: 100,
            bit: None
        }
    );
    assert_eq!(at("DM100"), at("D100"));
    assert_eq!(
        at("W10.03"),
        Address {
            area: Area::Work,
            word: 10,
            bit: Some(3)
        }
    );
    assert_eq!(
        at("0.01"),
        Address {
            area: Area::Cio,
            word: 0,
            bit: Some(1)
        }
    );
    assert_eq!(
        at("CIO100"),
        Address {
            area: Area::Cio,
            word: 100,
            bit: None
        }
    );
    assert_eq!(at("h5.15").area, Area::Holding);
    assert_eq!(at("A448").area, Area::Auxiliary);
    assert_eq!(at("E0_100").area, Area::Em(0));
    assert_eq!(at("EC_5").area, Area::Em(0x0C));
    assert_eq!(
        at("E100"),
        Address {
            area: Area::EmCurrent,
            word: 100,
            bit: None
        }
    );
    assert_eq!(at("T5").area, Area::Timer);
    assert_eq!(at("TIM5"), at("T5"));
    assert_eq!(at("C3").area, Area::Counter);
    assert_eq!(at("CNT3"), at("C3"));
}

#[test]
fn bad_addresses_say_why() {
    for (text, why) in [
        ("X1", "not an Omron address"),
        ("D", "not an Omron address"),
        ("W10.16", "00 to 15"),
        ("W512", "ends at 511"),
        ("D32768", "ends at 32767"),
        ("T5.01", "no bits"),
        ("E100.01", "needs its bank"),
        ("ED_1", "not an Omron address"),
        ("D1x", "decimal"),
    ] {
        let e = Address::parse(text).unwrap_err();
        assert!(e.contains(why), "{text}: {e}");
    }
}

#[test]
fn addresses_print_as_they_are_written() {
    for text in [
        "D100", "W10.03", "0.01", "100", "E0_100", "EC_5", "E100", "T5", "C3", "A448",
    ] {
        assert_eq!(at(text).to_string(), text);
    }
}

#[test]
fn codes_round_trip() {
    for area in [
        Area::Cio,
        Area::Work,
        Area::Holding,
        Area::Auxiliary,
        Area::Dm,
        Area::Em(3),
        Area::EmCurrent,
        Area::Timer,
        Area::Counter,
    ] {
        let back = Area::from_word_code(area.word_code(), area.base() + 7);
        assert_eq!(back, Some((area, 7)), "{area:?}");
        if let Some(code) = area.bit_code() {
            assert_eq!(Area::from_bit_code(code, area.base() + 7), Some((area, 7)));
        }
    }
    assert_eq!(Area::Dm.word_code(), 0x82);
    assert_eq!(Area::Cio.bit_code(), Some(0x30));
    assert_eq!(Area::Counter.base(), 0x8000);
    assert!(!Area::Auxiliary.writable(447));
    assert!(Area::Auxiliary.writable(448));
}
