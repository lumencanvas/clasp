//! Looking through a TwinCAT PLC for points: its programs and global
//! variable lists, their symbols, the members of structures and function
//! blocks, the elements of arrays. From the PLC's symbol upload, through
//! the connection any gateway here to it already has.

use ads::symbol::{Symbol, TypeMap};

use super::link::Link;
use super::value::{self, Shape};
use super::{resolve, symbols, Settings};
use crate::browse::{Browsed, Found, MOST_FOUND};
use crate::driver::Reading;

/// A symbol's flag for one the PLC does not let be written.
const READ_ONLY: u32 = 0x20;

/// Look through the PLC `settings` reach, at `at`: its programs and lists
/// when `None`, their symbols at a name such as `MAIN`, a structure's
/// members or an array's elements at a symbol's name.
pub async fn browse(settings: &Settings, at: Option<&str>) -> Result<Browsed, String> {
    let addr = resolve(&settings.addr).await.map_err(|e| e.to_string())?;
    let link = Link::open(addr, settings.source, settings.timeout)?;
    let at = at
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let looking = at.clone();
    let (found, more) = link
        .call(settings.target, settings.port, move |device| {
            let (symbols, types) = ads::symbol::get_symbol_info(device)?;
            let mut nodes = match look(&symbols, &types, looking.as_deref()) {
                Ok(nodes) => nodes,
                Err(why) => return Ok(Err(why)),
            };
            let more = nodes.len() > MOST_FOUND;
            nodes.truncate(MOST_FOUND);
            // Their values now, in one sum read.
            let places: Vec<(u32, u32, usize)> = nodes
                .iter()
                .filter_map(|n| n.place.map(|(g, o, shape)| (g, o, shape.size())))
                .collect();
            let mut sum = true;
            let mut values = symbols::read_many(device, &places, &mut sum)
                .unwrap_or_default()
                .into_iter();
            let found = nodes
                .into_iter()
                .map(|mut node| {
                    if let Some((_, _, shape)) = node.place {
                        if let Some(Ok(bytes)) = values.next() {
                            if let Reading::Good(v) = value::reading(shape, &bytes) {
                                node.found.value = Some(v);
                            }
                        }
                    }
                    node.found
                })
                .collect::<Vec<_>>();
            Ok(Ok((found, more)))
        })
        .await
        .map_err(|e| e.to_string())??;
    Ok(Browsed {
        at: at.unwrap_or_default(),
        found,
        more,
    })
}

/// Something found, and where its value is when it is one.
struct Node {
    found: Found,
    place: Option<(u32, u32, Shape)>,
}

/// One thing to look into: a symbol, a member or an element.
#[derive(Clone)]
struct Item {
    path: String,
    group: u32,
    /// None for a member the PLC keeps elsewhere (`AT %M`).
    offset: Option<u32>,
    size: usize,
    type_name: String,
    base_type: u32,
    read_only: bool,
}

impl Item {
    fn of(symbol: &Symbol) -> Item {
        Item {
            path: symbol.name.clone(),
            group: symbol.ix_group,
            offset: Some(symbol.ix_offset),
            size: symbol.size,
            type_name: symbol.typ.clone(),
            base_type: symbol.base_type,
            read_only: symbol.flags & READ_ONLY != 0,
        }
    }

    /// Its members, or its elements, or nothing.
    fn inside(&self, types: &TypeMap) -> Vec<Item> {
        if let Some((element, bounds)) = array(&self.type_name, types) {
            let count = bounds
                .iter()
                .map(|(lo, hi)| (hi - lo + 1).max(0) as usize)
                .product::<usize>()
                .max(1);
            let size = self.size / count;
            let (element_type, base) = match types.get(&element) {
                Some(t) => (t.name.clone(), t.base_type),
                None => (element.clone(), self.base_type),
            };
            return indexes(&bounds)
                .into_iter()
                .take(MOST_FOUND + 1)
                .enumerate()
                .map(|(k, index)| Item {
                    path: format!("{}[{index}]", self.path),
                    group: self.group,
                    offset: self.offset.map(|o| o + (k * size) as u32),
                    size,
                    type_name: element_type.clone(),
                    base_type: base,
                    read_only: self.read_only,
                })
                .collect();
        }
        let Some(ty) = types.get(&self.type_name) else {
            return Vec::new();
        };
        ty.fields
            .iter()
            .map(|f| Item {
                path: format!("{}.{}", self.path, f.name),
                group: self.group,
                offset: self.offset.zip(f.offset).map(|(a, b)| a + b),
                size: f.size,
                type_name: f.typ.clone(),
                base_type: f.base_type,
                read_only: self.read_only,
            })
            .collect()
    }

    fn node(&self, types: &TypeMap) -> Node {
        let name = self
            .path
            .rsplit(['.', '['])
            .next()
            .unwrap_or(&self.path)
            .trim_end_matches(']')
            .to_string();
        let shape = value::shape(self.base_type, &self.type_name, self.size, None).ok();
        let opens = !self.inside(types).is_empty();
        let class = if shape.is_some() {
            "variable"
        } else {
            "object"
        };
        Node {
            found: Found {
                source: self.path.clone(),
                name,
                label: None,
                class,
                opens,
                data_type: Some(self.type_name.clone()),
                kind: None,
                readable: shape.is_some(),
                writable: shape.is_some() && !self.read_only,
                value: None,
                unit: None,
                range: None,
                description: None,
            },
            place: shape.and_then(|shape| self.offset.map(|o| (self.group, o, shape))),
        }
    }
}

/// An array type's element type and bounds, from its name as TwinCAT
/// writes it: `ARRAY [0..9] OF REAL`. The bounds in the PLC's own type,
/// when it has one, come first.
fn array(type_name: &str, types: &TypeMap) -> Option<(String, Vec<(i32, i32)>)> {
    let upper = type_name.to_ascii_uppercase();
    if !upper.starts_with("ARRAY") {
        return None;
    }
    let open = type_name.find('[')?;
    let close = type_name.find(']')?;
    let of = upper.find(" OF ")?;
    if let Some(ty) = types.get(type_name).filter(|t| !t.array.is_empty()) {
        let of = upper.find(" OF ")?;
        return Some((type_name[of + 4..].trim().to_string(), ty.array.clone()));
    }
    let bounds = type_name[open + 1..close]
        .split(',')
        .map(|range| {
            let (lo, hi) = range.split_once("..")?;
            Some((lo.trim().parse().ok()?, hi.trim().parse().ok()?))
        })
        .collect::<Option<Vec<(i32, i32)>>>()?;
    Some((type_name[of + 4..].trim().to_string(), bounds))
}

/// Every index of an array with these bounds, first dimension slowest.
fn indexes(bounds: &[(i32, i32)]) -> Vec<String> {
    let mut out = vec![String::new()];
    for &(lo, hi) in bounds {
        let mut next = Vec::new();
        for prefix in &out {
            for i in lo..=hi {
                next.push(if prefix.is_empty() {
                    i.to_string()
                } else {
                    format!("{prefix},{i}")
                });
                if next.len() > MOST_FOUND {
                    return next;
                }
            }
        }
        out = next;
    }
    out
}

/// What is at `at`.
fn look(symbols: &[Symbol], types: &TypeMap, at: Option<&str>) -> Result<Vec<Node>, String> {
    let Some(at) = at else {
        // The programs and lists, and any symbol of its own.
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for symbol in symbols {
            match symbol.name.split_once('.') {
                Some((list, _)) if !list.is_empty() => {
                    if seen.insert(list.to_ascii_lowercase()) {
                        out.push(Node {
                            found: Found {
                                source: list.to_string(),
                                name: list.to_string(),
                                label: None,
                                class: "folder",
                                opens: true,
                                data_type: None,
                                kind: None,
                                readable: false,
                                writable: false,
                                value: None,
                                unit: None,
                                range: None,
                                description: None,
                            },
                            place: None,
                        });
                    }
                }
                _ => out.push(Item::of(symbol).node(types)),
            }
        }
        return Ok(out);
    };
    let lower = at.to_ascii_lowercase();
    let under = format!("{lower}.");
    let listed: Vec<Node> = symbols
        .iter()
        .filter(|s| {
            let name = s.name.to_ascii_lowercase();
            name.strip_prefix(&under)
                .is_some_and(|rest| !rest.contains('.'))
        })
        .map(|s| Item::of(s).node(types))
        .collect();
    if !listed.is_empty() {
        return Ok(listed);
    }
    // A symbol, then its members and elements down to `at`.
    let symbol = symbols
        .iter()
        .filter(|s| {
            let name = s.name.to_ascii_lowercase();
            lower == name
                || lower.starts_with(&format!("{name}."))
                || lower.starts_with(&format!("{name}["))
        })
        .max_by_key(|s| s.name.len())
        .ok_or_else(|| format!("the PLC has no symbol {at}"))?;
    let mut item = Item::of(symbol);
    while !item.path.eq_ignore_ascii_case(at) {
        item = item
            .inside(types)
            .into_iter()
            .filter(|i| {
                let path = i.path.to_ascii_lowercase();
                lower == path
                    || lower.starts_with(&format!("{path}."))
                    || lower.starts_with(&format!("{path}["))
            })
            .max_by_key(|i| i.path.len())
            .ok_or_else(|| format!("the PLC has no symbol {at}"))?;
    }
    let inside = item.inside(types);
    if inside.is_empty() {
        return Ok(vec![item.node(types)]);
    }
    Ok(inside.iter().map(|i| i.node(types)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn array_types_say_their_elements_and_bounds() {
        let types = TypeMap::new();
        assert_eq!(
            array("ARRAY [0..9] OF REAL", &types),
            Some(("REAL".into(), vec![(0, 9)]))
        );
        assert_eq!(
            array("ARRAY [1..2,0..1] OF ST_Motor", &types),
            Some(("ST_Motor".into(), vec![(1, 2), (0, 1)]))
        );
        assert_eq!(array("REAL", &types), None);
        assert_eq!(indexes(&[(1, 2), (0, 1)]), ["1,0", "1,1", "2,0", "2,1"]);
    }
}
