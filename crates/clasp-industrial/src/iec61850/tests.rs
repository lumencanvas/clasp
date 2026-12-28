use super::*;

fn point(source: &str) -> PointConfig {
    PointConfig {
        name: "p".into(),
        source: source.into(),
        ..Default::default()
    }
}

#[test]
fn a_reference_needs_no_type_and_writes_go_where_iec_61850_takes_them() {
    let s = Iec61850Sources;
    assert_eq!(
        s.resolve(&point("IED1LD0/MMXU1.TotW.mag.f[MX]"), None, Access::Read),
        Ok(None)
    );
    assert_eq!(
        s.resolve(
            &point("IED1LD0/PTOC1.StrVal.setMag.f[SP]"),
            None,
            Access::ReadWrite
        ),
        Ok(None)
    );
    assert_eq!(
        s.resolve(&point("IED1LD0/CSWI1.Pos[CO]"), None, Access::Write),
        Ok(None)
    );
    for (source, access, says) in [
        (
            "IED1LD0/MMXU1.TotW.mag.f[MX]",
            Access::ReadWrite,
            "is not written",
        ),
        (
            "IED1LD0/CSWI1.Pos[CO]",
            Access::Read,
            "give it access write",
        ),
        (
            "IED1LD0/CSWI1.Pos[CO]",
            Access::ReadWrite,
            "CSWI1.Pos.stVal[ST]",
        ),
        (
            "IED1LD0/CSWI1.Pos.Oper.ctlVal[CO]",
            Access::Write,
            "names a part of a control",
        ),
        ("IED1LD0/LLN0.brcb01[BR]", Access::Write, "is not written"),
        (
            "IED1LD0/MMXU1.TotW.mag.f",
            Access::Read,
            "functional constraint",
        ),
    ] {
        let e = s.resolve(&point(source), None, access).unwrap_err();
        assert!(e.contains(says), "{source}: {e}");
    }
    let mut ordered = point("IED1LD0/MMXU1.TotW.mag.f[MX]");
    ordered.order = Some("CDAB".into());
    assert!(s
        .resolve(&ordered, None, Access::Read)
        .unwrap_err()
        .contains("give no order"));
    assert!(s
        .resolve(
            &point("IED1LD0/MMXU1.TotW.mag.f[MX]"),
            Some(Kind::Bcd16),
            Access::Read
        )
        .unwrap_err()
        .contains("register devices"));
}
