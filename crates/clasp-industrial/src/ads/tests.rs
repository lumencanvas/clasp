use super::value::adst;
use super::*;

fn point(source: &str, order: Option<&str>) -> PointConfig {
    PointConfig {
        name: "p".into(),
        source: source.into(),
        order: order.map(String::from),
        ..Default::default()
    }
}

#[test]
fn a_symbol_needs_no_type_and_a_location_does() {
    let s = AdsSources;
    assert_eq!(
        s.resolve(&point("MAIN.fTemp", None), None, Access::Read),
        Ok(None)
    );
    assert_eq!(
        s.resolve(&point("GVL.w", None), Some(Kind::Int16), Access::Read),
        Ok(Some(Kind::Int16))
    );
    assert_eq!(
        s.resolve(&point("0x4020:10", None), Some(Kind::Uint16), Access::Read),
        Ok(Some(Kind::Uint16))
    );
    for (p, kind, says) in [
        (point("0x4020:10", None), None, "give the point a type"),
        (
            point("0x4020:10", None),
            Some(Kind::String(0)),
            "the string's length",
        ),
        (point("MAIN.x", Some("CDAB")), None, "give no order"),
        (point("MAIN.x", None), Some(Kind::Bcd16), "register devices"),
        (point("MAIN x", None), None, "not in a TwinCAT symbol"),
    ] {
        let e = s.resolve(&p, kind, Access::Read).unwrap_err();
        assert!(e.contains(says), "{}: {e}", p.source);
    }
}

fn info(base_type: u32, type_name: &str, size: usize) -> Info {
    Info {
        group: 0x4040,
        offset: 8,
        size,
        base_type,
        type_name: type_name.into(),
    }
}

#[test]
fn a_symbol_is_placed_by_what_the_plc_says() {
    assert_eq!(
        placed(&info(adst::REAL64, "LREAL", 8), None),
        Ok(Place {
            group: 0x4040,
            offset: 8,
            shape: Shape::One(Kind::Float64)
        })
    );
    // A PLC that says only where: the point's type says what.
    assert_eq!(
        placed(&info(0, "", 2), Some(Kind::Int16)).map(|p| p.shape),
        Ok(Shape::One(Kind::Int16))
    );
    assert_eq!(
        placed(&info(0, "", 81), Some(Kind::String(0))).map(|p| p.shape),
        Ok(Shape::Text(81))
    );
    let e = placed(&info(0, "", 2), None).unwrap_err();
    assert!(e.contains("give the point a type"), "{e}");
    let e = placed(&info(0, "", 2), Some(Kind::Float64)).unwrap_err();
    assert!(e.contains("fewer than its type takes"), "{e}");
    let e = placed(&info(adst::BIGTYPE, "ST_Motor", 16), None).unwrap_err();
    assert!(e.contains("Name.Member"), "{e}");
}
