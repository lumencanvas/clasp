//! The client against the controller in memory.

use std::time::Duration;

use enip::server::{Controller, Server, Udt};
use enip::{
    Client, Error, Messaging, Options, Route, Status, TagPath, Type, Value, STRING_HANDLE,
    STRING_SIZE,
};

async fn start(plc: &Controller, shape: impl FnOnce(Server) -> Server) -> String {
    let server = shape(Server::bind("127.0.0.1:0", plc.clone()).await.unwrap());
    let addr = server.local_addr().unwrap().to_string();
    tokio::spawn(server.run());
    addr
}

fn status(err: &Error) -> (u8, Option<u16>) {
    let s = err
        .status()
        .unwrap_or_else(|| panic!("not a refusal: {err}"));
    (s.general, s.ext())
}

fn line() -> Controller {
    let plc = Controller::new();
    plc.add("Speed", Value::Real(12.5)).unwrap();
    plc.add("Count", Value::Dint(41)).unwrap();
    plc.add("Run", Value::Bool(false)).unwrap();
    plc.add("Flags", Value::Dint(0)).unwrap();
    plc.add("Small", Value::Sint(-3)).unwrap();
    plc.add("Total", Value::Lint(1 << 40)).unwrap();
    plc.add("Program:Main.Step", Value::Int(3)).unwrap();
    plc.add_string("Recipe", "Line 1").unwrap();
    plc.add_array("Grid", Type::Dint, &[3, 4]).unwrap();
    let motor = Udt::new("Motor")
        .member("Amps", Type::Real)
        .member("Running", Type::Bool)
        .member("Fault", Type::Bool)
        .string("Name", 20)
        .array("History", Type::Int, 5);
    plc.add_udt("Pump", &motor).unwrap();
    plc.add("Limit", Value::Real(90.0)).unwrap();
    plc.read_only("Limit").unwrap();
    plc
}

#[tokio::test]
async fn atomic_tags_over_a_large_connection() {
    let plc = line();
    let addr = start(&plc, |s| s).await;
    let mut client = Client::connect(&addr, Options::slot(0)).await.unwrap();
    assert_eq!(client.messaging(), Messaging::Connected);
    assert_eq!(client.size(), 4002);
    assert_eq!(
        client.identity().unwrap().product_name,
        "enip test controller"
    );

    assert_eq!(client.read("Speed").await.unwrap(), Value::Real(12.5));
    assert_eq!(client.read("count").await.unwrap(), Value::Dint(41));
    assert_eq!(client.read("Small").await.unwrap(), Value::Sint(-3));
    assert_eq!(client.read("Total").await.unwrap(), Value::Lint(1 << 40));

    client.write("Speed", &Value::Real(-1.25)).await.unwrap();
    client.write("Run", &Value::Bool(true)).await.unwrap();
    assert_eq!(plc.get("Speed"), Some(Value::Real(-1.25)));
    assert_eq!(plc.get("Run"), Some(Value::Bool(true)));
    assert_eq!(client.read("Run").await.unwrap(), Value::Bool(true));
    client.close().await;
}

#[tokio::test]
async fn connections_fall_back_to_smaller_then_to_none() {
    let plc = line();
    let small = start(&plc, Server::without_large_forward_open).await;
    let mut client = Client::connect(&small, Options::slot(0)).await.unwrap();
    assert_eq!(
        (client.messaging(), client.size()),
        (Messaging::Connected, 504)
    );
    assert_eq!(client.read("Count").await.unwrap(), Value::Dint(41));

    let none = start(&plc, Server::without_connections).await;
    let mut client = Client::connect(&none, Options::slot(0)).await.unwrap();
    assert_eq!(
        (client.messaging(), client.size()),
        (Messaging::Unconnected, 504)
    );
    assert_eq!(client.read("Count").await.unwrap(), Value::Dint(41));

    let asked = Options::slot(0).messaging(Messaging::Unconnected);
    let mut client = Client::connect(&small, asked).await.unwrap();
    assert_eq!(client.messaging(), Messaging::Unconnected);
    client.write("Count", &Value::Dint(5)).await.unwrap();
    assert_eq!(plc.get("Count"), Some(Value::Dint(5)));
}

#[tokio::test]
async fn a_wrong_slot_is_found_when_connecting() {
    let plc = line();
    let addr = start(&plc, |s| s.slot(2)).await;
    let err = Client::connect(&addr, Options::slot(0))
        .await
        .err()
        .unwrap();
    assert!(matches!(err, Error::Refused(_)), "{err}");
    assert_eq!(status(&err), (0x01, Some(Status::LINK_ADDRESS_NOT_VALID)));
    assert!(err.to_string().contains("check the slot"), "{err}");

    let unconnected = Options::slot(0).messaging(Messaging::Unconnected);
    let err = Client::connect(&addr, unconnected).await.err().unwrap();
    assert!(err.status().unwrap().is_route(), "{err}");

    let mut right = Client::connect(&addr, Options::slot(2)).await.unwrap();
    assert_eq!(right.read("Count").await.unwrap(), Value::Dint(41));
}

#[tokio::test]
async fn a_micro800_takes_no_route() {
    let plc = line();
    let addr = start(&plc, Server::direct).await;
    for messaging in [Messaging::Connected, Messaging::Unconnected] {
        let mut client = Client::connect(&addr, Options::direct().messaging(messaging))
            .await
            .unwrap();
        assert_eq!(client.messaging(), messaging);
        assert_eq!(client.read("Speed").await.unwrap(), Value::Real(12.5));
    }
    assert!(Client::connect(&addr, Options::slot(0)).await.is_err());
}

#[tokio::test]
async fn strings_structures_arrays_and_program_tags() {
    let plc = line();
    let addr = start(&plc, |s| s).await;
    let mut client = Client::connect(&addr, Options::slot(0)).await.unwrap();

    let recipe = client.read("Recipe").await.unwrap();
    assert_eq!(recipe.as_string().as_deref(), Some("Line 1"));
    assert_eq!(recipe.ty(), Type::Struct(STRING_HANDLE));
    client
        .write(
            "Recipe",
            &Value::string(STRING_HANDLE, STRING_SIZE, "Línea 2").unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        plc.get("Recipe").unwrap().as_string().as_deref(),
        Some("Línea 2")
    );

    plc.set("Pump.Amps", Value::Real(3.5)).unwrap();
    plc.set("Pump.Fault", Value::Bool(true)).unwrap();
    plc.set_string("Pump.Name", "Feed pump").unwrap();
    assert_eq!(client.read("Pump.Amps").await.unwrap(), Value::Real(3.5));
    assert_eq!(
        client.read("Pump.Running").await.unwrap(),
        Value::Bool(false)
    );
    assert_eq!(client.read("Pump.Fault").await.unwrap(), Value::Bool(true));
    let name = client.read("Pump.Name").await.unwrap();
    assert_eq!(name.as_string().as_deref(), Some("Feed pump"));
    client
        .write("Pump.Running", &Value::Bool(true))
        .await
        .unwrap();
    assert_eq!(plc.get("Pump.Running"), Some(Value::Bool(true)));
    assert_eq!(
        plc.get("Pump.Fault"),
        Some(Value::Bool(true)),
        "the other bit is kept"
    );
    let Value::Struct { handle, data } = name else {
        panic!()
    };
    client
        .write(
            "Pump.Name",
            &Value::string(handle, data.len(), "Spare").unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        plc.get("Pump.Name").unwrap().as_string().as_deref(),
        Some("Spare")
    );
    client
        .write("Pump.History[4]", &Value::Int(-9))
        .await
        .unwrap();
    assert_eq!(plc.get("Pump.History[4]"), Some(Value::Int(-9)));

    client.write("Grid[2,3]", &Value::Dint(77)).await.unwrap();
    assert_eq!(client.read("Grid[2,3]").await.unwrap(), Value::Dint(77));
    assert_eq!(client.read("Grid[0,0]").await.unwrap(), Value::Dint(0));
    let (ty, row) = client
        .read_elements(&TagPath::parse("Grid[2,0]").unwrap(), 4)
        .await
        .unwrap();
    assert_eq!((ty, row.len()), (Type::Dint, 16));
    assert_eq!(&row[12..], &77i32.to_le_bytes());

    assert_eq!(
        client.read("Program:Main.Step").await.unwrap(),
        Value::Int(3)
    );
    client
        .write("Program:Main.Step", &Value::Int(4))
        .await
        .unwrap();
    assert_eq!(plc.get("Program:Main.Step"), Some(Value::Int(4)));
}

#[tokio::test]
async fn bits_of_an_integer_are_written_alone() {
    let plc = line();
    let addr = start(&plc, |s| s).await;
    let mut client = Client::connect(&addr, Options::slot(0)).await.unwrap();
    plc.set("Flags", Value::Dint(0b1001)).unwrap();
    assert_eq!(client.read("Flags.3").await.unwrap(), Value::Bool(true));
    assert_eq!(client.read("Flags.2").await.unwrap(), Value::Bool(false));
    client.write("Flags.2", &Value::Bool(true)).await.unwrap();
    client.write("Flags.0", &Value::Bool(false)).await.unwrap();
    client.write("Flags.31", &Value::Bool(true)).await.unwrap();
    assert_eq!(plc.get("Flags"), Some(Value::Dint(i32::MIN | 0b1100)));

    let err = client
        .write("Speed.1", &Value::Bool(true))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Invalid(_)), "{err}");
    let err = client
        .write("Flags.40", &Value::Bool(true))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Invalid(_)), "{err}");
    let err = client.write("Flags.1", &Value::Dint(1)).await.unwrap_err();
    assert!(matches!(err, Error::Invalid(_)), "{err}");
    assert!(client.read("Speed.1").await.is_err());
    assert_eq!(client.read("Count").await.unwrap(), Value::Dint(41));
}

#[tokio::test]
async fn refusals_leave_the_session_working() {
    let plc = line();
    let addr = start(&plc, |s| s).await;
    let mut client = Client::connect(&addr, Options::slot(0)).await.unwrap();
    let cases = [
        (client.read("Nothing").await.unwrap_err(), (0x04, None)),
        (client.read("Grid[3,0]").await.unwrap_err(), (0x05, None)),
        (client.read("Pump.Nothing").await.unwrap_err(), (0x04, None)),
        (
            client.write("Speed", &Value::Dint(1)).await.unwrap_err(),
            (0xFF, Some(Status::TYPE_MISMATCH)),
        ),
        (
            client.write("Limit", &Value::Real(1.0)).await.unwrap_err(),
            (0x0F, None),
        ),
    ];
    for (err, want) in cases {
        assert!(!err.is_link(), "{err}");
        assert_eq!(status(&err), want, "{err}");
    }
    assert!(!client.is_closed());
    assert_eq!(client.read("Limit").await.unwrap(), Value::Real(90.0));
}

#[tokio::test]
async fn many_tags_are_read_in_batches_in_order() {
    let plc = line();
    for i in 0..150 {
        plc.add(&format!("Tag_{i:03}"), Value::Dint(i)).unwrap();
    }
    let big = Udt::new("Blob").array("Bytes", Type::Sint, 700);
    plc.add_udt("Blob", &big).unwrap();
    plc.set("Blob.Bytes[699]", Value::Sint(7)).unwrap();
    let mut names: Vec<String> = (0..150).map(|i| format!("Tag_{i:03}")).collect();
    names.insert(10, "Missing".into());
    names.insert(60, "Blob".into());
    names.insert(90, "Flags.0".into());
    let tags: Vec<TagPath> = names.iter().map(|n| TagPath::parse(n).unwrap()).collect();

    for shape in [|s: Server| s, Server::without_batches] {
        let addr = start(&plc, shape).await;
        let options = Options::slot(0).messaging(Messaging::Unconnected);
        let mut client = Client::connect(&addr, options).await.unwrap();
        for _ in 0..2 {
            let values = client.read_many(&tags).await.unwrap();
            assert_eq!(values.len(), tags.len());
            let mut n = 0;
            for (name, value) in names.iter().zip(&values) {
                match name.as_str() {
                    "Missing" => assert_eq!(status(value.as_ref().unwrap_err()).0, 0x04),
                    "Blob" => {
                        let Ok(Value::Struct { data, .. }) = value else {
                            panic!("{value:?}")
                        };
                        assert_eq!((data.len(), data[699]), (700, 7));
                    }
                    "Flags.0" => assert_eq!(value.as_ref().unwrap(), &Value::Bool(false)),
                    _ => {
                        assert_eq!(value.as_ref().unwrap(), &Value::Dint(n));
                        n += 1;
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn values_bigger_than_a_message_go_in_fragments() {
    let plc = Controller::new();
    plc.add_udt("Blob", &Udt::new("Blob").array("Bytes", Type::Sint, 1500))
        .unwrap();
    let addr = start(&plc, Server::without_connections).await;
    let mut client = Client::connect(&addr, Options::slot(0)).await.unwrap();
    let Value::Struct { handle, mut data } = client.read("Blob").await.unwrap() else {
        panic!()
    };
    assert_eq!(data.len(), 1500);
    for (i, b) in data.iter_mut().enumerate() {
        *b = i as u8;
    }
    client
        .write(
            "Blob",
            &Value::Struct {
                handle,
                data: data.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(plc.get("Blob"), Some(Value::Struct { handle, data }));
}

#[tokio::test]
async fn the_tag_list_programs_and_templates() {
    let plc = line();
    for i in 0..60 {
        plc.add(
            &format!("A_rather_long_tag_name_for_paging_{i:02}"),
            Value::Int(0),
        )
        .unwrap();
    }
    let addr = start(&plc, Server::without_connections).await;
    let mut client = Client::connect(&addr, Options::slot(0)).await.unwrap();

    let tags = client.tags().await.unwrap();
    let names: Vec<&str> = tags.iter().map(|t| t.name.as_str()).collect();
    assert!(names.contains(&"Speed") && names.contains(&"A_rather_long_tag_name_for_paging_59"));
    assert!(!names.contains(&"Step") && !names.contains(&"Program:Main.Step"));
    let program = tags.iter().find(|t| t.program().is_some()).unwrap();
    assert_eq!(program.program(), Some("Main"));
    assert_eq!(tags.len(), 10 + 60 + 1);
    let grid = tags.iter().find(|t| t.name == "Grid").unwrap();
    assert_eq!(
        (grid.ty.atomic(), grid.dims.clone()),
        (Some(Type::Dint), vec![3, 4])
    );

    let step = client.program_tags("Main").await.unwrap();
    assert_eq!(step.len(), 1);
    assert_eq!(step[0].name, "Program:Main.Step");
    assert_eq!(step[0].ty.atomic(), Some(Type::Int));
    let err = client.program_tags("Nothing").await.unwrap_err();
    assert_eq!(status(&err).0, 0x04);

    let pump = tags.iter().find(|t| t.name == "Pump").unwrap();
    let motor = client.template(pump.ty.template().unwrap()).await.unwrap();
    assert_eq!(motor.name, "Motor");
    let shown: Vec<&str> = motor
        .members
        .iter()
        .filter(|m| !m.hidden())
        .map(|m| m.name.as_str())
        .collect();
    assert_eq!(shown, ["Amps", "Running", "Fault", "Name", "History"]);
    let fault = motor.members.iter().find(|m| m.name == "Fault").unwrap();
    assert_eq!(fault.bit(), Some(1));
    let history = motor.members.iter().find(|m| m.name == "History").unwrap();
    assert_eq!(
        (history.ty.atomic(), history.array_len()),
        (Some(Type::Int), Some(5))
    );
    let name = motor.members.iter().find(|m| m.name == "Name").unwrap();
    let string = client.template(name.ty.template().unwrap()).await.unwrap();
    assert_eq!(string.string_capacity(), Some(20));

    let recipe = tags.iter().find(|t| t.name == "Recipe").unwrap();
    let string = client
        .template(recipe.ty.template().unwrap())
        .await
        .unwrap();
    assert_eq!(
        (string.name.as_str(), string.handle, string.size),
        ("STRING", STRING_HANDLE, 88)
    );
    assert_eq!(string.string_capacity(), Some(82));
}

#[tokio::test]
async fn a_silent_device_times_out() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });
    let options = Options::slot(0).timeout(Duration::from_millis(200));
    let err = Client::connect(addr, options).await.err().unwrap();
    assert!(matches!(err, Error::Timeout(_)), "{err}");
    assert!(err.is_link());
}

#[tokio::test]
async fn routes_are_checked_before_anything_is_sent() {
    assert!(Route::parse("1,0,2").is_err());
    assert!(TagPath::parse("Speed.").is_err());
    let plc = line();
    let addr = start(&plc, |s| s).await;
    let mut client = Client::connect(&addr, Options::slot(0)).await.unwrap();
    assert!(matches!(client.read("1Bad").await, Err(Error::Invalid(_))));
    assert_eq!(client.read("Count").await.unwrap(), Value::Dint(41));
}
