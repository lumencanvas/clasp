//! A check on a raw OSC datagram before it is decoded.
//!
//! rosc's decoder recurses once per nested bundle with no limit: a 64 KB
//! datagram holds about 3000 levels, which overflows a worker thread's
//! stack and aborts the process. Anything that decodes OSC from the
//! network (the router's OSC server, the OSC bridge) counts the nesting
//! first, on the bytes, with [`osc_nesting_within`].

/// Deepest bundle nesting accepted. Real OSC senders nest a level or two.
pub const MAX_OSC_BUNDLE_DEPTH: usize = 8;

const BUNDLE_TAG: &[u8] = b"#bundle\0";
/// The tag and its 8-byte time tag.
const BUNDLE_HEADER: usize = 16;

/// Whether the bundles in `data` nest at most `max` deep. Malformed sizes
/// are left for the decoder to reject.
pub fn osc_nesting_within(data: &[u8], max: usize) -> bool {
    if !data.starts_with(BUNDLE_TAG) {
        return true;
    }
    if max == 0 {
        return false;
    }
    let mut rest = data.get(BUNDLE_HEADER..).unwrap_or_default();
    while let Some(size) = rest.get(..4) {
        let size = u32::from_be_bytes([size[0], size[1], size[2], size[3]]) as usize;
        rest = &rest[4..];
        let Some(element) = rest.get(..size) else {
            return true;
        };
        if !osc_nesting_within(element, max - 1) {
            return false;
        }
        rest = &rest[size..];
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nested(depth: usize) -> Vec<u8> {
        let mut packet = b"/a\0\0,i\0\0\0\0\0\x01".to_vec();
        for _ in 0..depth {
            let mut bundle = BUNDLE_TAG.to_vec();
            bundle.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
            bundle.extend_from_slice(&(packet.len() as u32).to_be_bytes());
            bundle.extend_from_slice(&packet);
            packet = bundle;
        }
        packet
    }

    #[test]
    fn nesting_is_counted_to_the_limit() {
        assert!(osc_nesting_within(&nested(0), MAX_OSC_BUNDLE_DEPTH));
        assert!(osc_nesting_within(
            &nested(MAX_OSC_BUNDLE_DEPTH),
            MAX_OSC_BUNDLE_DEPTH
        ));
        assert!(!osc_nesting_within(
            &nested(MAX_OSC_BUNDLE_DEPTH + 1),
            MAX_OSC_BUNDLE_DEPTH
        ));
        // What one Linux datagram holds, without deep recursion here.
        assert!(!osc_nesting_within(&nested(3000), MAX_OSC_BUNDLE_DEPTH));
    }

    #[test]
    fn a_deep_element_after_shallow_ones_is_found() {
        let mut bundle = BUNDLE_TAG.to_vec();
        bundle.extend_from_slice(&[0; 8]);
        for element in [nested(0), nested(1), nested(MAX_OSC_BUNDLE_DEPTH)] {
            bundle.extend_from_slice(&(element.len() as u32).to_be_bytes());
            bundle.extend_from_slice(&element);
        }
        assert!(!osc_nesting_within(&bundle, MAX_OSC_BUNDLE_DEPTH));
    }

    #[test]
    fn malformed_sizes_are_left_to_the_decoder() {
        let mut bundle = BUNDLE_TAG.to_vec();
        bundle.extend_from_slice(&[0; 8]);
        bundle.extend_from_slice(&u32::MAX.to_be_bytes());
        assert!(osc_nesting_within(&bundle, MAX_OSC_BUNDLE_DEPTH));
        assert!(osc_nesting_within(b"#bundle\0", MAX_OSC_BUNDLE_DEPTH));
    }
}
