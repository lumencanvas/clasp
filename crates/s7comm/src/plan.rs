//! How many requests a read or write takes. Items go into a request while
//! they fit in the PDU, at most 20 to one, as older CPUs take no more. An
//! item that fits in a request goes whole, never torn across two; a bigger
//! one is cut into pieces, filling each request.

/// The most items in one request.
pub(crate) const MOST_ITEMS: usize = 20;

/// A piece of an item, in bytes from the item's start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Part {
    pub item: usize,
    pub offset: u32,
    pub len: u32,
}

/// The requests that read `items`, each a length in bytes and the size of
/// its area's unit (2 for timers and counters, 1 otherwise).
pub(crate) fn reads(items: &[(u32, u32)], pdu: u16) -> Vec<Vec<Part>> {
    // The answer is the bigger: a 12-byte header, 2 bytes of parameters,
    // and 4 bytes before each item's data. The request takes 12 bytes for
    // each item's address after its own 12.
    let most = MOST_ITEMS
        .min(usize::from(pdu).saturating_sub(12) / 12)
        .max(1);
    pack(items, pdu, 14, 4, most)
}

/// The requests that write `items`.
pub(crate) fn writes(items: &[(u32, u32)], pdu: u16) -> Vec<Vec<Part>> {
    // A 10-byte header, 2 bytes of parameters, and for each item 12 bytes
    // of address and 4 before its data.
    pack(items, pdu, 12, 16, MOST_ITEMS)
}

/// The most data one item can carry in a request.
pub(crate) fn most_data(pdu: u16, head: usize, per_item: usize) -> u32 {
    let room = usize::from(pdu).saturating_sub(head + per_item) as u32;
    room - room % 2
}

fn pack(
    items: &[(u32, u32)],
    pdu: u16,
    head: usize,
    per_item: usize,
    most: usize,
) -> Vec<Vec<Part>> {
    let whole = most_data(pdu, head, per_item);
    let mut requests = Vec::new();
    let mut current: Vec<Part> = Vec::new();
    let mut used = head;
    let mut flush = |current: &mut Vec<Part>, used: &mut usize| {
        if !current.is_empty() {
            requests.push(std::mem::take(current));
        }
        *used = head;
    };
    for (item, &(len, unit)) in items.iter().enumerate() {
        let unit = unit.max(1);
        let mut offset = 0;
        while offset < len {
            if current.len() == most {
                flush(&mut current, &mut used);
            }
            let left = len - offset;
            let room = most_data(pdu, used, per_item);
            let take = if left <= whole {
                // Whole, here or in the next request.
                if left > room {
                    flush(&mut current, &mut used);
                    continue;
                }
                left
            } else {
                // Cut, to fill this request.
                let take = room - room % unit;
                if take == 0 {
                    flush(&mut current, &mut used);
                    continue;
                }
                take
            };
            current.push(Part {
                item,
                offset,
                len: take,
            });
            used += per_item + (take + take % 2) as usize;
            offset += take;
        }
    }
    flush(&mut current, &mut used);
    requests
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes(requests: &[Vec<Part>]) -> Vec<Vec<(usize, u32)>> {
        requests
            .iter()
            .map(|r| r.iter().map(|p| (p.item, p.len)).collect())
            .collect()
    }

    #[test]
    fn small_items_share_a_request_and_never_tear() {
        // 240 bytes: 222 of data for one item alone.
        let plan = reads(&[(100, 1), (100, 1), (100, 1)], 240);
        assert_eq!(sizes(&plan), [vec![(0, 100), (1, 100)], vec![(2, 100)]]);
        assert_eq!(sizes(&reads(&[(222, 1)], 240)), [vec![(0, 222)]]);
        assert_eq!(
            sizes(&reads(&[(1, 1), (221, 1)], 240)),
            [vec![(0, 1)], vec![(1, 221)]]
        );
    }

    #[test]
    fn a_big_item_is_cut_to_fill_each_request() {
        let plan = reads(&[(10, 1), (500, 1)], 240);
        assert_eq!(
            sizes(&plan),
            [vec![(0, 10), (1, 208)], vec![(1, 222)], vec![(1, 70)]]
        );
        let offsets: Vec<u32> = plan
            .iter()
            .flatten()
            .filter(|p| p.item == 1)
            .map(|p| p.offset)
            .collect();
        assert_eq!(offsets, [0, 208, 430]);
        // Timers are cut on whole timers.
        assert!(reads(&[(1000, 2)], 240)
            .iter()
            .flatten()
            .all(|p| p.len % 2 == 0));
    }

    #[test]
    fn a_request_takes_at_most_twenty_items() {
        let plan = reads(&[(2, 1); 45], 960);
        assert_eq!(plan.iter().map(Vec::len).collect::<Vec<_>>(), [20, 20, 5]);
        // At 240 bytes, the addresses alone cap a request at 19.
        assert_eq!(reads(&[(1, 1); 19], 240).len(), 1);
        assert_eq!(reads(&[(1, 1); 20], 240).len(), 2);
    }

    #[test]
    fn a_write_carries_its_data_in_the_request() {
        // 240 - 12 - 16 = 212 bytes for one item alone.
        assert_eq!(sizes(&writes(&[(212, 1)], 240)), [vec![(0, 212)]]);
        assert_eq!(
            sizes(&writes(&[(213, 1)], 240)),
            [vec![(0, 212)], vec![(0, 1)]]
        );
        assert_eq!(
            sizes(&writes(&[(4, 1), (1, 1), (4, 1)], 240)),
            [vec![(0, 4), (1, 1), (2, 4)]]
        );
    }
}
