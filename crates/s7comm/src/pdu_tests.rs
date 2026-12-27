use super::*;

#[test]
fn a_setup_asks_for_one_job_at_a_time() {
    assert_eq!(
        job(0, &setup(480), &[]),
        [0x32, 0x01, 0, 0, 0, 0, 0, 8, 0, 0, 0xF0, 0, 0, 1, 0, 1, 0x01, 0xE0]
    );
    assert_eq!(setup_size(&setup(960)).unwrap(), 960);
    assert!(setup_size(&[READ, 1]).is_err());
}

#[test]
fn an_item_address_counts_bits_and_timers_by_number() {
    // DB1.DBB0, 4 bytes: the read every S7 trace begins with.
    assert_eq!(
        items(READ, &[Spec::bytes(Area::DataBlock(1), 0, 4)]),
        [0x04, 0x01, 0x12, 0x0A, 0x10, 0x02, 0x00, 0x04, 0x00, 0x01, 0x84, 0x00, 0x00, 0x00]
    );
    // M10.3 is bit 83 of the flags.
    let bit = items(WRITE, &[Spec::bit(Area::Flags, 10, 3)]);
    assert_eq!(
        &bit[2..],
        [0x12, 0x0A, 0x10, 0x01, 0, 1, 0, 0, 0x83, 0, 0, 83]
    );
    // T5 is timer 5, not byte 5.
    let timer = items(READ, &[Spec::bytes(Area::Timers, 5, 1)]);
    assert_eq!(
        &timer[2..],
        [0x12, 0x0A, 0x10, 0x1D, 0, 1, 0, 0, 0x1D, 0, 0, 5]
    );
}

#[test]
fn an_ack_carries_the_plcs_refusal() {
    let mut refused = vec![0x32, 0x03, 0, 0, 0, 7, 0, 2, 0, 0, 0x81, 0x04, 0x04, 0x00];
    let pdu = parse(&refused).unwrap();
    assert_eq!(pdu.pdu_ref, 7);
    assert_eq!(
        pdu.error,
        Some(HeaderError {
            class: 0x81,
            code: 0x04
        })
    );
    assert_eq!(pdu.params, [0x04, 0x00]);
    assert!(pdu.error.unwrap().to_string().contains("PUT/GET"));
    refused.truncate(12);
    assert!(parse(&refused).is_err(), "params missing");
    assert!(parse(&[0x33; 12]).is_err());
}

#[test]
fn read_answers_put_a_fill_byte_after_odd_items_but_the_last() {
    let mut data = Vec::new();
    put_data(&mut data, SUCCESS, DATA_BYTES, &[1, 2, 3], false);
    put_data(&mut data, ItemError::NO_SUCH_OBJECT, 0, &[], false);
    put_data(&mut data, SUCCESS, DATA_BIT, &[1], false);
    put_data(&mut data, SUCCESS, DATA_OCTETS, &[9], true);
    assert_eq!(
        data,
        [
            0xFF, 0x04, 0, 24, 1, 2, 3, 0, // three bytes, 24 bits, filled
            0x0A, 0x00, 0, 0, // refused
            0xFF, 0x03, 0, 1, 1, 0, // one bit
            0xFF, 0x09, 0, 1, 9 // last: no fill
        ]
    );
    assert_eq!(
        read_answer(&data, 4).unwrap(),
        [
            Ok(vec![1, 2, 3]),
            Err(ItemError { code: 0x0A }),
            Ok(vec![1]),
            Ok(vec![9])
        ]
    );
    assert!(read_answer(&data, 5).is_err());
    assert!(read_answer(&data[..20], 4).is_err(), "cut short");
}

#[test]
fn a_write_answer_is_a_return_code_each() {
    assert_eq!(
        write_answer(&[0xFF, 0x05], 2).unwrap(),
        [Ok(()), Err(ItemError { code: 5 })]
    );
    assert!(write_answer(&[0xFF], 2).is_err());
}
