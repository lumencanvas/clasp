use super::*;
use opcua_pubsub::{BuiltinType, FieldMetaData};

fn reading(value: Value) -> Reading {
    Reading {
        value,
        status: None,
        datatype: None,
    }
}

fn sample(kind: Kind, sequence: Option<u32>, fields: Vec<(Slot, Reading)>) -> Sample {
    Sample {
        kind,
        sequence,
        wrap: 1 << 16,
        status: None,
        name: None,
        fields,
    }
}

fn sets() -> Sets {
    Sets::new("/ps", None, HashMap::new())
}

fn values(sets: &mut Sets) -> HashMap<String, Value> {
    std::mem::take(&mut sets.out)
        .into_iter()
        .map(|o| match o {
            Out::Set(a, v) | Out::Event(a, v) => (a, v),
        })
        .collect()
}

#[test]
fn unnamed_fields_by_number_then_by_metadata() {
    let mut s = sets();
    let key = Key::new("2234", 62541);
    let t0 = Instant::now();
    s.take(
        &key,
        sample(
            Kind::Data,
            Some(1),
            vec![
                (Slot::Index(0), reading(Value::Int(5))),
                (Slot::Index(1), reading(Value::Bool(true))),
            ],
        ),
        t0,
    );
    let seen = values(&mut s);
    assert_eq!(seen["/ps/2234/62541/field0"], Value::Int(5));
    assert_eq!(seen["/ps/2234/62541/field1"], Value::Bool(true));
    assert!(std::mem::take(&mut s.announce));
    assert_eq!(s.writers[&key].fields[0].datatype, Some("i64"));

    let mut temp = FieldMetaData::scalar("Temp", BuiltinType::Double);
    temp.description.text = Some("boiler water".into());
    let metadata = DataSetMetaData {
        name: "Boiler".into(),
        fields: vec![FieldMetaData::scalar("Count", BuiltinType::UInt32), temp],
        ..DataSetMetaData::default()
    };
    s.describe(
        key.clone(),
        Known {
            metadata,
            units: vec![None, Some("°C".into())],
        },
    );
    assert!(s.announce);
    let w = &s.writers[&key];
    assert_eq!(w.folder, "/ps/2234/Boiler");
    assert_eq!(w.fields[1].unit.as_deref(), Some("°C"));
    assert_eq!(w.fields[1].datatype, Some("f64"));
    assert_eq!(w.fields[1].description.as_deref(), Some("boiler water"));
    s.take(
        &key,
        sample(
            Kind::Delta,
            Some(2),
            vec![(Slot::Index(1), reading(Value::Float(61.5)))],
        ),
        t0,
    );
    assert_eq!(values(&mut s)["/ps/2234/Boiler/Temp"], Value::Float(61.5));
}

#[test]
fn json_fields_by_name_and_events() {
    let mut s = sets();
    let key = Key::new("edge", "line1");
    let t0 = Instant::now();
    let mut first = sample(
        Kind::Data,
        None,
        vec![(Slot::Name("speed rpm".into()), reading(Value::Int(1200)))],
    );
    first.name = Some("Line 1".into());
    s.take(&key, first, t0);
    assert_eq!(
        values(&mut s)["/ps/edge/Line_1/speed_rpm"],
        Value::Int(1200)
    );
    s.take(
        &key,
        sample(
            Kind::Event,
            None,
            vec![(
                Slot::Name("alarm".into()),
                reading(Value::String("hot".into())),
            )],
        ),
        t0,
    );
    let out = std::mem::take(&mut s.out);
    assert_eq!(
        out,
        vec![Out::Event(
            "/ps/edge/Line_1".into(),
            Value::Map(HashMap::from([(
                "alarm".into(),
                Value::String("hot".into())
            )]))
        )]
    );
}

#[test]
fn statuses_say_quality() {
    let mut s = sets();
    let key = Key::new("p", 1);
    let t0 = Instant::now();
    let field = |value, status| {
        vec![(
            Slot::Index(0),
            Reading {
                value,
                status: Some(StatusCode(status)),
                datatype: None,
            },
        )]
    };
    s.take(&key, sample(Kind::Data, None, field(Value::Int(1), 0)), t0);
    let seen = values(&mut s);
    assert_eq!(seen["/ps/p/1/field0"], Value::Int(1));
    assert!(
        !seen.contains_key("/ps/_quality/p/1/field0"),
        "good says nothing"
    );
    // Bad: the value is kept, the status named.
    s.take(
        &key,
        sample(Kind::Data, None, field(Value::Int(9), 0x808C_0000)),
        t0,
    );
    let seen = values(&mut s);
    assert!(!seen.contains_key("/ps/p/1/field0"));
    assert_eq!(
        seen["/ps/_quality/p/1/field0"],
        Value::String("BadSensorFailure".into())
    );
    assert_eq!(s.counts(), (1, vec![]));
    // Uncertain: the value goes, in doubt.
    s.take(
        &key,
        sample(Kind::Data, None, field(Value::Int(2), 0x4090_0000)),
        t0,
    );
    let seen = values(&mut s);
    assert_eq!(seen["/ps/p/1/field0"], Value::Int(2));
    assert_eq!(
        seen["/ps/_quality/p/1/field0"],
        Value::String("UncertainLastUsableValue".into())
    );
    assert_eq!(s.counts(), (0, vec!["p/1/field0".to_string()]));
    // The message's status stands for fields without one.
    let mut whole = sample(
        Kind::Data,
        None,
        vec![(Slot::Index(0), reading(Value::Int(3)))],
    );
    whole.status = Some(StatusCode(0x8000_0000));
    s.take(&key, whole, t0);
    assert_eq!(
        values(&mut s)["/ps/_quality/p/1/field0"],
        Value::String("Bad".into())
    );
    s.take(&key, sample(Kind::Data, None, field(Value::Int(3), 0)), t0);
    let seen = values(&mut s);
    assert_eq!(seen["/ps/p/1/field0"], Value::Int(3));
    assert_eq!(seen["/ps/_quality/p/1/field0"], Value::Null);
}

#[test]
fn silence_puts_a_writer_in_doubt() {
    let mut s = sets();
    let key = Key::new("p", 1);
    let t0 = Instant::now();
    let one = |n| {
        sample(
            Kind::Data,
            None,
            vec![(Slot::Index(0), reading(Value::Int(n)))],
        )
    };
    for i in 0..5 {
        s.take(&key, one(i), t0 + Duration::from_millis(100 * i as u64));
    }
    values(&mut s);
    let last = t0 + Duration::from_millis(400);
    // Every 100 ms: in doubt after a second, the least.
    s.check(last + Duration::from_millis(900));
    assert!(s.out.is_empty());
    s.check(last + Duration::from_millis(1000));
    let seen = values(&mut s);
    assert_eq!(
        seen["/ps/_quality/p/1/field0"],
        Value::String("uncertain: nothing heard for 1 s".into())
    );
    assert_eq!(s.counts().1, vec!["p/1/field0".to_string()]);
    // A keep alive is heard: good again.
    s.take(
        &key,
        sample(Kind::KeepAlive, None, vec![]),
        last + Duration::from_secs(2),
    );
    assert_eq!(values(&mut s)["/ps/_quality/p/1/field0"], Value::Null);
    // Never in doubt when told so.
    let mut never = Sets::new("/ps", Some(Duration::ZERO), HashMap::new());
    never.take(&key, one(1), t0);
    never.out.clear();
    never.check(t0 + Duration::from_secs(3600));
    assert!(never.out.is_empty());
}

#[test]
fn sequence_numbers_count_losses_and_drop_repeats() {
    let mut s = sets();
    let key = Key::new("p", 1);
    let t0 = Instant::now();
    let one = |seq, n| {
        sample(
            Kind::Data,
            Some(seq),
            vec![(Slot::Index(0), reading(Value::Int(n)))],
        )
    };
    s.take(&key, one(65534, 1), t0);
    s.take(&key, one(65535, 2), t0);
    s.take(&key, one(2, 3), t0);
    assert_eq!(s.lost, 2, "0 and 1 lost across the wrap");
    values(&mut s);
    s.take(&key, one(2, 4), t0);
    s.take(&key, one(1, 5), t0);
    assert_eq!(s.late, 2);
    assert!(
        values(&mut s).is_empty(),
        "a repeat and a late one are dropped"
    );
    assert_eq!(s.messages, 5);
}

#[test]
fn folders_do_not_collide() {
    let mut s = sets();
    let t0 = Instant::now();
    let mut named = |writer: u16| {
        let mut x = sample(
            Kind::Data,
            None,
            vec![(Slot::Index(0), reading(Value::Int(1)))],
        );
        x.name = Some("Drive".into());
        s.take(&Key::new("_hidden", writer), x, t0);
    };
    named(1);
    named(2);
    assert_eq!(
        s.writers[&Key::new("_hidden", 1)].folder,
        "/ps/p_hidden/Drive"
    );
    assert_eq!(s.writers[&Key::new("_hidden", 2)].folder, "/ps/p_hidden/2");
}
