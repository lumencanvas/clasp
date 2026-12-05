//! A frame must not make the decoder reserve far more memory than its own
//! size. Counts read off the wire bound how many elements a frame may hold,
//! not how much memory to set aside before reading them.

use clasp_core::codec::decode_message;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let live = LIVE.fetch_add(layout.size(), Ordering::SeqCst) + layout.size();
        PEAK.fetch_max(live, Ordering::SeqCst);
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::SeqCst);
        System.dealloc(ptr, layout)
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// Tests share the counters, so they run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

/// Bytes allocated at the peak while decoding `frame`, above what was live
/// before.
fn peak_while_decoding(frame: &[u8]) -> usize {
    let base = LIVE.load(Ordering::SeqCst);
    PEAK.store(base, Ordering::SeqCst);
    let _ = decode_message(frame);
    PEAK.load(Ordering::SeqCst) - base
}

const LIMIT: usize = 64 * 1024;

/// A PUBLISH whose value is `levels` nested arrays (or maps), each claiming
/// 65535 elements, with nothing after the claims.
fn nested(levels: usize, tag: u8) -> Vec<u8> {
    let mut frame = vec![0x20, 0x40, 0x00, 0x02, b'/', b'a', 0x01];
    for _ in 0..levels {
        frame.push(tag);
        frame.extend_from_slice(&[0xFF, 0xFF]);
        if tag == 0x0B {
            // map key "k", then the value's type comes next
            frame.extend_from_slice(&[0x00, 0x01, b'k']);
        }
    }
    frame
}

#[test]
fn nested_array_claims_do_not_reserve_memory() {
    let _guard = SERIAL.lock().unwrap();
    let frame = nested(30, 0x0A);
    let peak = peak_while_decoding(&frame);
    assert!(
        peak < LIMIT,
        "a {} byte frame reserved {peak} bytes",
        frame.len()
    );
}

#[test]
fn nested_map_claims_do_not_reserve_memory() {
    let _guard = SERIAL.lock().unwrap();
    let frame = nested(30, 0x0B);
    let peak = peak_while_decoding(&frame);
    assert!(
        peak < LIMIT,
        "a {} byte frame reserved {peak} bytes",
        frame.len()
    );
}

/// Every top-level message with a u16 element count, claiming 65535 and
/// ending there.
#[test]
fn message_level_claims_do_not_reserve_memory() {
    let _guard = SERIAL.lock().unwrap();
    let frames: Vec<(&str, Vec<u8>)> = vec![
        ("SNAPSHOT", vec![0x23, 0xFF, 0xFF]),
        ("RESULT", vec![0x61, 0xFF, 0xFF]),
        ("ANNOUNCE", vec![0x03, 0x00, 0x01, b'/', 0xFF, 0xFF]),
        ("BUNDLE", vec![0x30, 0x00, 0xFF, 0xFF]),
    ];
    for (name, frame) in frames {
        let peak = peak_while_decoding(&frame);
        assert!(
            peak < LIMIT,
            "{name}: a {} byte frame reserved {peak} bytes",
            frame.len()
        );
    }
}
