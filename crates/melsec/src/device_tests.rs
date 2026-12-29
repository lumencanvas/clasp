use super::*;

fn parsed(text: &str) -> Address {
    Address::parse(text, Series::Q).unwrap()
}

#[test]
fn addresses_as_gx_works_writes_them() {
    assert_eq!(
        parsed("D100"),
        Address {
            device: Device::D,
            number: 100,
            bit: None
        }
    );
    assert_eq!(parsed("m0").device, Device::M);
    assert_eq!(parsed("X1F").number, 0x1F);
    assert_eq!(
        parsed("XA0").number,
        0xA0,
        "a hex number may start with a letter"
    );
    assert_eq!(parsed("BF").number, 0xF);
    assert_eq!(parsed("DXA").device, Device::DX);
    assert_eq!(parsed("SB1F").device, Device::SB);
    assert_eq!(parsed("SD10").device, Device::SD);
    assert_eq!(parsed("SM400").device, Device::SM);
    assert_eq!(parsed("ZR100000").number, 100_000, "ZR is decimal");
    assert_eq!(parsed("STN3").device, Device::STN);
    assert_eq!(parsed("TN5").device, Device::TN);
    assert_eq!(parsed("D100.F").bit, Some(15));
    assert_eq!(
        parsed("W1A.3"),
        Address {
            device: Device::W,
            number: 0x1A,
            bit: Some(3)
        }
    );
    assert_eq!(parsed("X1F").to_string(), "X1F");
    assert_eq!(parsed("D100.a").to_string(), "D100.A");
}

#[test]
fn addresses_that_are_wrong_say_why() {
    let why = |text: &str| Address::parse(text, Series::Q).unwrap_err();
    assert!(why("Q100").contains("not a MELSEC device"));
    assert!(why("D1A").contains("decimal"));
    assert!(why("M5.1").contains("bit device"));
    assert!(why("D100.G").contains("0 to F"));
    assert!(why("D").contains("give a device and a number"));
    assert!(why("RD0").contains("series iqr"));
    assert!(why("ZR16777216").contains("series iqr"));
    assert!(Address::parse("RD0", Series::IqR).is_ok());
}

#[test]
fn x_and_y_are_octal_on_an_iq_f() {
    let x = Address::parse("X17", Series::IqF).unwrap();
    assert_eq!(x.number, 0o17);
    assert_eq!(x.to_string_for(Series::IqF), "X17");
    assert!(Address::parse("X8", Series::IqF)
        .unwrap_err()
        .contains("octal"));
    assert_eq!(Address::parse("D8", Series::IqF).unwrap().number, 8);
}

#[test]
fn codes_both_ways() {
    for device in Device::ALL {
        assert_eq!(Device::from_code(device.code()), Some(*device));
        assert_eq!(Device::from_ascii(&device.ascii_code(false)), Some(*device));
        assert_eq!(Device::from_ascii(&device.ascii_code(true)), Some(*device));
        assert_eq!(Device::named(device.name()), Some(*device));
    }
    assert_eq!(Device::D.ascii_code(false), "D*");
    assert_eq!(Device::D.ascii_code(true), "D***");
    assert_eq!(Device::STN.ascii_code(false), "SN");
    assert_eq!(Device::STN.ascii_code(true), "STN*");
    assert_eq!(Series::parse("FX5U"), Ok(Series::IqF));
    assert_eq!(Series::parse("iQ-R"), Ok(Series::IqR));
}
