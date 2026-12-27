//! Block planning: one read for points that sit together.
//!
//! Points of one poll group are sorted by area and offset and merged into
//! blocks while the next point starts within `max_gap` units of the
//! block's end and the block stays within the area's read limit. A point
//! that overlaps another (two bits of one register) shares its block.

use super::{AreaInfo, Location};

/// One read, and the points it carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub area: u32,
    pub start: u32,
    pub count: u32,
    /// Each point's index, and where its first unit is in the block.
    pub points: Vec<(usize, u32)>,
}

/// One point to place: its index, location and length in units.
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    pub index: usize,
    pub location: Location,
    pub units: u32,
}

/// The blocks that read `points`. `area` describes each area;
/// `max_block` lowers its read limit.
pub fn plan(
    points: &[Placed],
    area: impl Fn(u32) -> AreaInfo,
    max_gap: u32,
    max_block: Option<u32>,
) -> Vec<Block> {
    let mut sorted: Vec<Placed> = points.to_vec();
    sorted.sort_by_key(|p| (p.location.area, p.location.offset, p.index));
    let mut blocks: Vec<Block> = Vec::new();
    for p in sorted {
        let info = area(p.location.area);
        let limit = max_block
            .map_or(info.max_units, |m| m.min(info.max_units))
            .max(p.units);
        let end = p.location.offset + p.units;
        if let Some(block) = blocks.last_mut() {
            let block_end = block.start + block.count;
            let fits = block.area == p.location.area
                && p.location.offset <= block_end.saturating_add(max_gap)
                && end.max(block_end) - block.start <= limit;
            if fits {
                block.count = end.max(block_end) - block.start;
                block
                    .points
                    .push((p.index, p.location.offset - block.start));
                continue;
            }
        }
        blocks.push(Block {
            area: p.location.area,
            start: p.location.offset,
            count: p.units,
            points: vec![(p.index, 0)],
        });
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Unit;

    fn registers(_: u32) -> AreaInfo {
        AreaInfo {
            name: "holding registers",
            unit: Unit::Bytes(2),
            max_units: 10,
            readable: true,
            writable: true,
        }
    }

    fn at(index: usize, area: u32, offset: u32, units: u32) -> Placed {
        Placed {
            index,
            location: Location {
                area,
                offset,
                bit: None,
            },
            units,
        }
    }

    #[test]
    fn adjacent_points_share_a_read_and_a_gap_splits_them() {
        let points = [at(0, 4, 0, 2), at(1, 4, 2, 1), at(2, 4, 5, 1)];
        let blocks = plan(&points, registers, 0, None);
        assert_eq!(
            blocks,
            vec![
                Block {
                    area: 4,
                    start: 0,
                    count: 3,
                    points: vec![(0, 0), (1, 2)]
                },
                Block {
                    area: 4,
                    start: 5,
                    count: 1,
                    points: vec![(2, 0)]
                },
            ]
        );
        // Allowing a gap of two unread registers merges them.
        let merged = plan(&points, registers, 2, None);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].count, 6);
        assert_eq!(merged[0].points, vec![(0, 0), (1, 2), (2, 5)]);
    }

    #[test]
    fn areas_never_mix_and_the_read_limit_splits() {
        let points = [
            at(0, 3, 0, 1),
            at(1, 4, 1, 1),
            at(2, 4, 0, 6),
            at(3, 4, 6, 6),
        ];
        let blocks = plan(&points, registers, 0, None);
        assert_eq!(blocks.len(), 3);
        assert_eq!((blocks[0].area, blocks[0].count), (3, 1));
        // Point 1 sits inside point 2, so they share a read.
        assert_eq!(blocks[1].points, vec![(2, 0), (1, 1)]);
        assert_eq!((blocks[1].start, blocks[1].count), (0, 6));
        assert_eq!((blocks[2].start, blocks[2].count), (6, 6));
        // A lower max_block splits sooner.
        let small = plan(&[at(0, 4, 0, 1), at(1, 4, 1, 1)], registers, 0, Some(1));
        assert_eq!(small.len(), 2);
    }
}
