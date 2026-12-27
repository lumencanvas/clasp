//! Looking through an OPC UA server's address space for points: the
//! objects and variables under a node, each variable with its data type,
//! access, value now, and unit and range when the server gives them
//! (an AnalogItem's EngineeringUnits and EURange).

use clasp_core::Value;
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use ua::client::Session;
use ua::types::{
    AttributeId, BrowseDescription, BrowseDirection, BrowseResultMask, ByteString, DataValue,
    EUInformation, ExpandedNodeId, NodeClass, NodeId, ObjectId, Range, ReadValueId,
    ReferenceDescription, ReferenceTypeId, TimestampsToReturn, Variant,
};

use super::session::{self, build_client, words};
use super::source::parse;
use super::trust::Complaint;
use super::value::{from_variant, name};
use super::Settings;
use crate::browse::{Browsed, Found, MOST_FOUND};

/// FolderType, the type definition of a plain folder.
const FOLDER_TYPE: u32 = 61;
/// The most nodes asked about in one request, under most servers' limits.
const PER_REQUEST: usize = 100;
/// A value longer than this is not shown.
const LONGEST_PREVIEW: usize = 32;

/// Look through the server `settings` names, under the node `at` (the
/// Objects folder when `None`).
pub async fn browse(settings: &Settings, at: Option<&str>) -> Result<Browsed, String> {
    let limit = (settings.timeout * 3).max(Duration::from_secs(10));
    let complaint = Complaint::default();
    let mut client = build_client(settings, &complaint)?;
    let work = async {
        let live = session::open(&mut client, settings, &complaint, Box::new(|_| {})).await?;
        let found = look(&live.session, at).await;
        live.close().await;
        found
    };
    match tokio::time::timeout(limit, work).await {
        Ok(found) => found,
        Err(_) => Err(format!(
            "{} did not answer in {} ms",
            settings.url,
            limit.as_millis()
        )),
    }
}

/// A node's namespace URIs by index, to name nodes by URI.
struct Names {
    uris: HashMap<u16, String>,
}

impl Names {
    /// The source a point would name `node` by: in namespace 0 as is,
    /// else with its namespace's URI, which stays right if the server
    /// renumbers its namespaces.
    fn source(&self, node: &NodeId) -> String {
        let text = node.to_string();
        if node.namespace == 0 {
            return text;
        }
        let ident = text.split_once(';').map_or(text.as_str(), |(_, rest)| rest);
        match self.uris.get(&node.namespace) {
            Some(uri) => format!("nsu={uri};{ident}"),
            None => text,
        }
    }

    /// The node on this server a reference points to, if it is on this
    /// server.
    fn local(&self, id: &ExpandedNodeId) -> Option<NodeId> {
        if id.server_index != 0 {
            return None;
        }
        let mut node = id.node_id.clone();
        if let Some(uri) = id.namespace_uri.value() {
            node.namespace = *self.uris.iter().find(|(_, u)| *u == uri)?.0;
        }
        Some(node)
    }
}

async fn look(session: &Session, at: Option<&str>) -> Result<Browsed, String> {
    let table = session
        .read_namespace_array()
        .await
        .map_err(|e| words(&e))?;
    let names = Names {
        uris: table
            .known_namespaces()
            .iter()
            .map(|(uri, index)| (*index, uri.clone()))
            .collect(),
    };
    let start = match at.map(str::trim).filter(|s| !s.is_empty()) {
        None => NodeId::from(ObjectId::ObjectsFolder),
        Some(text) => {
            let source = parse(text)?;
            let mut node = source.node;
            if let Some(uri) = source.uri {
                node.namespace = table
                    .get_index(&uri)
                    .ok_or_else(|| format!("the server has no namespace {uri}"))?;
            }
            node
        }
    };
    let (references, more) = children(session, &start).await?;
    let mut seen = HashSet::new();
    let nodes: Vec<(NodeId, ReferenceDescription)> = references
        .into_iter()
        .filter_map(|r| Some((names.local(&r.node_id)?, r)))
        .filter(|(node, _)| seen.insert(node.clone()))
        .collect();
    let variables: Vec<NodeId> = nodes
        .iter()
        .filter(|(_, r)| r.node_class == NodeClass::Variable)
        .map(|(node, _)| node.clone())
        .collect();
    let inside = insides(session, &variables).await?;
    let details = details(session, &variables, &inside).await?;
    let found = nodes
        .iter()
        .map(|(node, r)| {
            let name = r.browse_name.name.value().clone().unwrap_or_default();
            let label = r
                .display_name
                .text
                .value()
                .clone()
                .filter(|l| !l.is_empty() && *l != name);
            let mut found = Found {
                source: names.source(node),
                name,
                label,
                class: "object",
                opens: true,
                data_type: None,
                kind: None,
                readable: false,
                writable: false,
                value: None,
                unit: None,
                range: None,
                description: None,
            };
            if r.node_class == NodeClass::Variable {
                found.class = "variable";
                found.opens = inside.get(node).is_some_and(|i| i.opens);
                if let Some(d) = details.get(node) {
                    found.data_type = d.data_type.clone();
                    found.readable = d.readable;
                    found.writable = d.writable;
                    found.value = d.value.clone();
                    found.unit = d.unit.clone();
                    found.range = d.range;
                    found.description = d.description.clone();
                }
            } else if r.type_definition.node_id == NodeId::new(0, FOLDER_TYPE) {
                found.class = "folder";
            }
            found
        })
        .collect();
    Ok(Browsed {
        at: names.source(&start),
        found,
        more,
    })
}

fn description(node: NodeId, result_mask: BrowseResultMask) -> BrowseDescription {
    BrowseDescription {
        node_id: node,
        browse_direction: BrowseDirection::Forward,
        reference_type_id: ReferenceTypeId::HierarchicalReferences.into(),
        include_subtypes: true,
        node_class_mask: NodeClass::Object as u32 | NodeClass::Variable as u32,
        result_mask: result_mask as u32,
    }
}

/// The objects and variables under `node`, at most [`MOST_FOUND`], and
/// whether there were more.
async fn children(
    session: &Session,
    node: &NodeId,
) -> Result<(Vec<ReferenceDescription>, bool), String> {
    let mut results = session
        .browse(&[description(node.clone(), BrowseResultMask::All)], 0, None)
        .await
        .map_err(|e| words(&e))?;
    let mut found = Vec::new();
    loop {
        let Some(result) = results.pop() else {
            return Ok((found, false));
        };
        if result.status_code.is_bad() {
            return Err(name(result.status_code));
        }
        found.extend(result.references.unwrap_or_default());
        let point: ByteString = result.continuation_point;
        if point.is_null_or_empty() {
            return Ok((found, false));
        }
        if found.len() >= MOST_FOUND {
            found.truncate(MOST_FOUND);
            let _ = session.browse_next(true, &[point]).await;
            return Ok((found, true));
        }
        results = session
            .browse_next(false, &[point])
            .await
            .map_err(|e| words(&e))?;
    }
}

/// What a variable holds beneath it.
#[derive(Default)]
struct Inside {
    /// It has components to look through, not only properties.
    opens: bool,
    range: Option<NodeId>,
    unit: Option<NodeId>,
}

/// For each variable, its EURange and EngineeringUnits properties, and
/// whether it has more beneath it.
async fn insides(
    session: &Session,
    variables: &[NodeId],
) -> Result<HashMap<NodeId, Inside>, String> {
    let mut all = HashMap::new();
    for chunk in variables.chunks(PER_REQUEST) {
        let asks: Vec<BrowseDescription> = chunk
            .iter()
            .map(|node| description(node.clone(), BrowseResultMask::All))
            .collect();
        let results = session
            .browse(&asks, 50, None)
            .await
            .map_err(|e| words(&e))?;
        let points: Vec<ByteString> = results
            .iter()
            .map(|r| r.continuation_point.clone())
            .filter(|p| !p.is_null_or_empty())
            .collect();
        if !points.is_empty() {
            let _ = session.browse_next(true, &points).await;
        }
        for (node, result) in chunk.iter().zip(results) {
            let mut inside = Inside::default();
            for r in result.references.unwrap_or_default() {
                let property = r.reference_type_id == ReferenceTypeId::HasProperty;
                let child = r.node_id.node_id.clone();
                match (
                    property,
                    r.browse_name.namespace_index,
                    r.browse_name.name.as_ref(),
                ) {
                    (true, 0, "EURange") => inside.range = Some(child),
                    (true, 0, "EngineeringUnits") => inside.unit = Some(child),
                    (true, _, _) => {}
                    (false, _, _) => inside.opens = true,
                }
            }
            all.insert(node.clone(), inside);
        }
    }
    Ok(all)
}

/// What a variable is, read from the server.
struct Detail {
    data_type: Option<String>,
    readable: bool,
    writable: bool,
    value: Option<Value>,
    unit: Option<String>,
    range: Option<[f64; 2]>,
    description: Option<String>,
}

const ATTRIBUTES: [AttributeId; 5] = [
    AttributeId::Value,
    AttributeId::DataType,
    AttributeId::AccessLevel,
    AttributeId::UserAccessLevel,
    AttributeId::Description,
];

async fn read(session: &Session, asks: Vec<ReadValueId>) -> Result<Vec<DataValue>, String> {
    let mut all = Vec::with_capacity(asks.len());
    for chunk in asks.chunks(PER_REQUEST * ATTRIBUTES.len()) {
        let mut values = session
            .read(chunk, TimestampsToReturn::Neither, 0.0)
            .await
            .map_err(|e| words(&e))?;
        values.resize_with(chunk.len(), DataValue::default);
        all.extend(values);
    }
    Ok(all)
}

fn ask(node: &NodeId, attribute: AttributeId) -> ReadValueId {
    ReadValueId {
        node_id: node.clone(),
        attribute_id: attribute as u32,
        ..Default::default()
    }
}

/// The value of a read that went through.
fn good(data: &DataValue) -> Option<&Variant> {
    if data.status().is_bad() {
        return None;
    }
    data.value.as_ref()
}

async fn details(
    session: &Session,
    variables: &[NodeId],
    inside: &HashMap<NodeId, Inside>,
) -> Result<HashMap<NodeId, Detail>, String> {
    let mut asks: Vec<ReadValueId> = variables
        .iter()
        .flat_map(|node| ATTRIBUTES.iter().map(move |a| ask(node, *a)))
        .collect();
    // Then each variable's unit and range, where it has them.
    let mut extra = Vec::new();
    for node in variables {
        if let Some(i) = inside.get(node) {
            for property in [&i.unit, &i.range].into_iter().flatten() {
                extra.push(property.clone());
                asks.push(ask(property, AttributeId::Value));
            }
        }
    }
    let values = read(session, asks).await?;
    let (attributes, properties) = values.split_at(variables.len() * ATTRIBUTES.len());
    let property: HashMap<&NodeId, &DataValue> = extra.iter().zip(properties).collect();

    // Data types outside the built-in ones are named by the server.
    let mut types: Vec<NodeId> = attributes
        .chunks(ATTRIBUTES.len())
        .filter_map(|a| match good(&a[1]) {
            Some(Variant::NodeId(id)) if built_in(id).is_none() => Some((**id).clone()),
            _ => None,
        })
        .collect();
    types.sort_by_key(|t| t.to_string());
    types.dedup();
    let type_names: HashMap<NodeId, String> = if types.is_empty() {
        HashMap::new()
    } else {
        let asks = types
            .iter()
            .map(|t| ask(t, AttributeId::DisplayName))
            .collect();
        let names = read(session, asks).await?;
        types
            .into_iter()
            .zip(names)
            .filter_map(|(t, data)| match good(&data) {
                Some(Variant::LocalizedText(text)) => Some((t, text.text.value().clone()?)),
                _ => None,
            })
            .collect()
    };

    let mut all = HashMap::new();
    for (node, a) in variables.iter().zip(attributes.chunks(ATTRIBUTES.len())) {
        let access = match (good(&a[3]), good(&a[2])) {
            (Some(Variant::Byte(level)), _) | (None, Some(Variant::Byte(level))) => *level,
            _ => 1,
        };
        let data_type = match good(&a[1]) {
            Some(Variant::NodeId(id)) => built_in(id)
                .map(str::to_string)
                .or_else(|| type_names.get(id.as_ref()).cloned()),
            _ => None,
        };
        let i = inside.get(node);
        let unit = i
            .and_then(|i| i.unit.as_ref())
            .and_then(|p| property.get(p))
            .and_then(|data| good(data))
            .and_then(unit_of);
        let range = i
            .and_then(|i| i.range.as_ref())
            .and_then(|p| property.get(p))
            .and_then(|data| good(data))
            .and_then(range_of);
        let description = match good(&a[4]) {
            Some(Variant::LocalizedText(text)) => {
                text.text.value().clone().filter(|t| !t.is_empty())
            }
            _ => None,
        };
        all.insert(
            node.clone(),
            Detail {
                data_type,
                readable: access & 1 != 0,
                writable: access & 2 != 0,
                value: good(&a[0]).and_then(preview),
                unit,
                range,
                description,
            },
        );
    }
    Ok(all)
}

/// A value short enough to show.
fn preview(variant: &Variant) -> Option<Value> {
    let value = from_variant(variant).ok()?;
    let long = match &value {
        Value::Array(items) => items.len() > LONGEST_PREVIEW,
        Value::String(text) => text.chars().count() > 200,
        Value::Bytes(bytes) => bytes.len() > LONGEST_PREVIEW,
        _ => false,
    };
    (!long).then_some(value)
}

fn unit_of(variant: &Variant) -> Option<String> {
    let Variant::ExtensionObject(object) = variant else {
        return None;
    };
    let info = object.inner_as::<EUInformation>()?;
    info.display_name
        .text
        .value()
        .clone()
        .filter(|u| !u.is_empty())
}

fn range_of(variant: &Variant) -> Option<[f64; 2]> {
    let Variant::ExtensionObject(object) = variant else {
        return None;
    };
    let range = object.inner_as::<Range>()?;
    (range.low.is_finite() && range.high.is_finite() && range.low < range.high)
        .then_some([range.low, range.high])
}

/// The name of a built-in data type, as OPC UA numbers them in namespace 0.
fn built_in(id: &NodeId) -> Option<&'static str> {
    if id.namespace != 0 {
        return None;
    }
    let ua::types::Identifier::Numeric(n) = id.identifier else {
        return None;
    };
    Some(match n {
        1 => "Boolean",
        2 => "SByte",
        3 => "Byte",
        4 => "Int16",
        5 => "UInt16",
        6 => "Int32",
        7 => "UInt32",
        8 => "Int64",
        9 => "UInt64",
        10 => "Float",
        11 => "Double",
        12 => "String",
        13 => "DateTime",
        14 => "Guid",
        15 => "ByteString",
        17 => "NodeId",
        19 => "StatusCode",
        20 => "QualifiedName",
        21 => "LocalizedText",
        22 => "Structure",
        24 => "BaseDataType",
        26 => "Number",
        27 => "Integer",
        28 => "UInteger",
        29 => "Enumeration",
        290 => "Duration",
        294 => "UtcTime",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_node_is_named_by_its_namespace_uri() {
        let names = Names {
            uris: HashMap::from([(2, "urn:plant".to_string())]),
        };
        assert_eq!(
            names.source(&NodeId::new(2, "Line1.Temp")),
            "nsu=urn:plant;s=Line1.Temp"
        );
        assert_eq!(names.source(&NodeId::new(0, 2258u32)), "i=2258");
        assert_eq!(names.source(&NodeId::new(5, 7u32)), "ns=5;i=7");
        let by_uri = ExpandedNodeId {
            node_id: NodeId::new(0, "Temp"),
            namespace_uri: "urn:plant".into(),
            server_index: 0,
        };
        assert_eq!(names.local(&by_uri), Some(NodeId::new(2, "Temp")));
        let remote = ExpandedNodeId {
            server_index: 1,
            ..by_uri
        };
        assert_eq!(names.local(&remote), None);
    }

    #[test]
    fn built_in_types_have_names_and_long_values_no_preview() {
        assert_eq!(built_in(&NodeId::new(0, 11u32)), Some("Double"));
        assert_eq!(built_in(&NodeId::new(2, 11u32)), None);
        assert_eq!(preview(&Variant::from(2.5f64)), Some(Value::Float(2.5)));
        let long: Vec<i32> = (0..100).collect();
        assert_eq!(preview(&Variant::from(long)), None);
    }
}
