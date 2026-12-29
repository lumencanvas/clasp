use super::*;

fn read_d100(code: Code, frame: Frame) -> Vec<u8> {
    let head = Head {
        frame,
        serial: 0x1234,
        target: Target::default(),
    };
    build(code, head, false, |w| {
        w.word(0x0010);
        w.word(READ);
        w.word(subcommand(false, false));
        w.device(Device::D, 100, Series::Q);
        w.word(3);
    })
}

#[test]
fn a_3e_binary_read_is_as_the_manual_shows() {
    assert_eq!(
        read_d100(Code::Binary, Frame::E3),
        [
            0x50, 0x00, 0x00, 0xFF, 0xFF, 0x03, 0x00, 0x0C, 0x00, 0x10, 0x00, 0x01, 0x04, 0x00,
            0x00, 0x64, 0x00, 0x00, 0xA8, 0x03, 0x00
        ]
    );
}

#[test]
fn a_3e_ascii_read_writes_each_number_in_hex_characters() {
    assert_eq!(
        String::from_utf8(read_d100(Code::Ascii, Frame::E3)).unwrap(),
        "500000FF03FF000018001004010000D*0001000003"
    );
}

#[test]
fn a_4e_frame_carries_its_serial() {
    let frame = read_d100(Code::Binary, Frame::E4);
    assert_eq!(&frame[..6], &[0x54, 0x00, 0x34, 0x12, 0x00, 0x00]);
    let (head, answer, rest) = parse(Code::Binary, &frame).unwrap();
    assert_eq!(head.serial, 0x1234);
    assert!(!answer);
    assert_eq!(rest.len(), 12);
    let ascii = read_d100(Code::Ascii, Frame::E4);
    assert!(ascii.starts_with(b"540012340000"));
    assert_eq!(parse(Code::Ascii, &ascii).unwrap().0.serial, 0x1234);
}

#[test]
fn heads_and_lengths() {
    for code in [Code::Binary, Code::Ascii] {
        for frame in [Frame::E3, Frame::E4] {
            let bytes = read_d100(code, frame);
            let len = declared_len(code, &bytes[..head_len(code, frame)]).unwrap();
            assert_eq!(
                len,
                bytes.len() - head_len(code, frame),
                "{code:?} {frame:?}"
            );
            assert_eq!(sniff([bytes[0], bytes[1]]), Some((code, frame, false)));
        }
    }
}

#[test]
fn a_length_that_does_not_match_is_refused() {
    let mut frame = read_d100(Code::Binary, Frame::E3);
    frame.pop();
    assert!(parse(Code::Binary, &frame).is_err());
    let ascii = read_d100(Code::Ascii, Frame::E3);
    assert!(parse(Code::Binary, &ascii)
        .unwrap_err()
        .to_string()
        .contains("ASCII"));
}

#[test]
fn bits_and_words_both_ways() {
    let bits = [true, false, false, true, true];
    for code in [Code::Binary, Code::Ascii] {
        let mut w = Writer {
            code,
            buf: Vec::new(),
        };
        w.bits(&bits);
        w.words(&[0x1234, 0xABCD]);
        w.device(Device::X, 0x1F, Series::Q);
        w.device(Device::RD, 70_000_000, Series::IqR);
        if code == Code::Binary {
            assert_eq!(&w.buf[..3], &[0x10, 0x01, 0x10]);
            assert_eq!(&w.buf[3..7], &[0x34, 0x12, 0xCD, 0xAB]);
        } else {
            assert!(w.buf.starts_with(b"100111234ABCDX*00001FRD**70000000"));
        }
        let mut r = Reader::new(code, &w.buf);
        assert_eq!(r.bits(5).unwrap(), bits);
        assert_eq!(r.words(2).unwrap(), [0x1234, 0xABCD]);
        assert_eq!(r.device(Series::Q).unwrap(), (Device::X, 0x1F));
        assert_eq!(r.device(Series::IqR).unwrap(), (Device::RD, 70_000_000));
        assert_eq!(r.remaining(), 0);
    }
}

#[test]
fn decimal_devices_are_decimal_digits_in_ascii() {
    let mut w = Writer {
        code: Code::Ascii,
        buf: Vec::new(),
    };
    w.device(Device::D, 1234, Series::Q);
    w.device(Device::X, 0o17, Series::IqF);
    assert_eq!(String::from_utf8(w.buf).unwrap(), "D*001234X*000017");
}
