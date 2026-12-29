//! The device model a probe gives: devices, their components, and the
//! data items each reports.

use roxmltree::Node;

use crate::error::Error;
use crate::xml;

/// What a data item reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    /// A measured value: a position, a speed, a temperature.
    Sample,
    /// A state or a discrete value: availability, execution, a program.
    Event,
    /// The health of a component: normal, warning or fault.
    Condition,
}

impl Category {
    fn parse(text: &str) -> Option<Category> {
        match text {
            "SAMPLE" => Some(Category::Sample),
            "EVENT" => Some(Category::Event),
            "CONDITION" => Some(Category::Condition),
            _ => None,
        }
    }
}

/// One data item of a device.
#[derive(Clone, Debug, PartialEq)]
pub struct DataItem {
    /// Unique in the agent.
    pub id: String,
    /// Its name, which many data items do not have.
    pub name: Option<String>,
    pub category: Category,
    /// Its type, such as `POSITION` or `EXECUTION`.
    pub kind: String,
    pub sub_type: Option<String>,
    /// Units, such as `MILLIMETER` or `CELSIUS`.
    pub units: Option<String>,
    /// `VALUE` unless it is a `DATA_SET`, `TABLE` or `TIME_SERIES`.
    pub representation: String,
    /// The components it sits in, from the device down, each by its name
    /// or else its id: `["base", "X"]`.
    pub path: Vec<String>,
}

impl DataItem {
    /// A data item with an id, a category and a type, at the device itself.
    pub fn new(id: &str, category: Category, kind: &str) -> DataItem {
        DataItem {
            id: id.to_string(),
            name: None,
            category,
            kind: kind.to_string(),
            sub_type: None,
            units: None,
            representation: "VALUE".into(),
            path: Vec::new(),
        }
    }

    pub fn named(mut self, name: &str) -> DataItem {
        self.name = Some(name.to_string());
        self
    }

    pub fn sub_type(mut self, sub_type: &str) -> DataItem {
        self.sub_type = Some(sub_type.to_string());
        self
    }

    pub fn units(mut self, units: &str) -> DataItem {
        self.units = Some(units.to_string());
        self
    }

    pub fn representation(mut self, representation: &str) -> DataItem {
        self.representation = representation.to_string();
        self
    }

    /// In the components named, from the device down.
    pub fn at(mut self, path: &[&str]) -> DataItem {
        self.path = path.iter().map(|p| p.to_string()).collect();
        self
    }

    /// Its name, or its id when it has none.
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

/// One device, or the agent itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub uuid: Option<String>,
    /// Whether this is the agent's own device, which reports on the agent
    /// and its adapters.
    pub agent: bool,
    pub data_items: Vec<DataItem>,
}

impl Device {
    /// A device with these data items.
    pub fn new(id: &str, name: &str, data_items: Vec<DataItem>) -> Device {
        Device {
            id: id.to_string(),
            name: name.to_string(),
            uuid: None,
            agent: false,
            data_items,
        }
    }
}

/// What a probe says.
#[derive(Clone, Debug, PartialEq)]
pub struct Probe {
    pub instance_id: u64,
    pub version: Option<String>,
    pub devices: Vec<Device>,
}

/// Read a probe document.
pub fn parse_probe(text: &str) -> Result<Probe, Error> {
    let doc = xml::document(text, "MTConnectDevices")?;
    let root = doc.root_element();
    let header = xml::child(root, "Header")
        .ok_or_else(|| Error::Document("a probe without a header".into()))?;
    let instance_id = xml::number(header, "instanceId")?;
    let mut devices = Vec::new();
    if let Some(list) = xml::child(root, "Devices") {
        for node in list.children().filter(Node::is_element) {
            let tag = node.tag_name().name();
            if tag != "Device" && tag != "Agent" {
                continue;
            }
            let mut data_items = Vec::new();
            items(node, &mut Vec::new(), &mut data_items)?;
            devices.push(Device {
                id: node.attribute("id").unwrap_or_default().to_string(),
                name: node
                    .attribute("name")
                    .or(node.attribute("id"))
                    .unwrap_or_default()
                    .to_string(),
                uuid: node.attribute("uuid").map(str::to_string),
                agent: tag == "Agent",
                data_items,
            });
        }
    }
    Ok(Probe {
        instance_id,
        version: header.attribute("version").map(str::to_string),
        devices,
    })
}

/// The data items of `node` and of every component under it.
/// The deepest components nest: a probe deeper than this is refused, not
/// followed until the stack runs out.
const DEEPEST: usize = 64;

fn items(node: Node, path: &mut Vec<String>, out: &mut Vec<DataItem>) -> Result<(), Error> {
    if path.len() > DEEPEST {
        return Err(Error::Document(format!(
            "components nested deeper than {DEEPEST}"
        )));
    }
    if let Some(list) = xml::child(node, "DataItems") {
        for item in list.children().filter(|n| n.has_tag_name_local("DataItem")) {
            let id = item
                .attribute("id")
                .ok_or_else(|| Error::Document("a data item without an id".into()))?;
            let category = item
                .attribute("category")
                .and_then(Category::parse)
                .ok_or_else(|| Error::Document(format!("data item {id} has no category")))?;
            out.push(DataItem {
                id: id.to_string(),
                name: item.attribute("name").map(str::to_string),
                category,
                kind: item.attribute("type").unwrap_or_default().to_string(),
                sub_type: item.attribute("subType").map(str::to_string),
                units: item.attribute("units").map(str::to_string),
                representation: item
                    .attribute("representation")
                    .unwrap_or("VALUE")
                    .to_string(),
                path: path.clone(),
            });
        }
    }
    if let Some(list) = xml::child(node, "Components") {
        for component in list.children().filter(Node::is_element) {
            let label = component
                .attribute("name")
                .or(component.attribute("id"))
                .unwrap_or(component.tag_name().name());
            path.push(label.to_string());
            items(component, path, out)?;
            path.pop();
        }
    }
    Ok(())
}

/// Local names, whatever namespace a document's version gives them.
trait Local {
    fn has_tag_name_local(&self, name: &str) -> bool;
}

impl Local for Node<'_, '_> {
    fn has_tag_name_local(&self, name: &str) -> bool {
        self.is_element() && self.tag_name().name() == name
    }
}
