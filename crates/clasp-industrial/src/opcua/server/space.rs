//! The params a server serves, as OPC UA nodes.
//!
//! A param's node id is its CLASP address, as a string in the server's
//! namespace (`nsu=urn:clasp;s=/plant/line1/temp`), and each segment on
//! the way is a folder (`/plant/line1/`), under one folder for the
//! namespace in Objects. A variable is typed by its first value and only
//! widens (see [`Kind`]). Every number is a Double: a CLASP number is
//! whole or not by chance (a JavaScript client sends 1.0 as 1), and a
//! client keeps a variable's DataType from when it first looked, so a type
//! that changed under it would refuse its writes. A write to a param that
//! holds a whole number reaches the router as one when it is whole.
//!
//! A gateway's `_status` and `_quality` beside the params give their
//! status codes: a point the gateway could not read is Bad, one in doubt
//! is Uncertain, and every point of a gateway that is not up is
//! UncertainLastUsableValue. They are not served as variables themselves.

use clasp_core::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::{error::TrySendError, Sender};
use tracing::warn;
use ua::nodes::{AccessLevel, NodeType, VariableBuilder};
use ua::server::node_manager::memory::SimpleNodeManager;
use ua::server::SubscriptionCache;
use ua::types::{
    DataTypeId, DataValue, DateTime, NodeId, NumericRange, QualifiedName, StatusCode,
    VariableTypeId, Variant,
};

use crate::opcua::value::from_variant;
use crate::shape::Kind;

/// What a variable holds, as its write callback needs to know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shape {
    kind: Kind,
    /// Text that is the JSON of a map or a list, so a write is read as JSON.
    json: bool,
}

/// What a gateway beside the params says of itself.
#[derive(Default)]
struct Gateway {
    up: bool,
    doubtful: HashSet<String>,
}

struct Var {
    kind: Option<Kind>,
    value: Value,
    /// When the value last changed: its source timestamp, which a change
    /// of status alone keeps.
    at: DateTime,
}

/// What a client's write comes to, for the bridge.
#[derive(Debug, PartialEq)]
pub(super) enum Wrote {
    /// A value for the router.
    Value(String, Value),
    /// A write refused, and why.
    Refused(String, String),
}

/// The served params.
pub(super) struct Space {
    manager: Arc<SimpleNodeManager>,
    subscriptions: Arc<SubscriptionCache>,
    ns: u16,
    namespace: String,
    writes: bool,
    folders: HashSet<String>,
    vars: HashMap<String, Var>,
    shapes: Arc<Mutex<HashMap<String, Shape>>>,
    /// Why a point is not good, by its address.
    quality: HashMap<String, String>,
    /// Gateways by the namespace their `_status` is in.
    gateways: HashMap<String, Gateway>,
    wrote: Sender<Wrote>,
}

impl Space {
    pub fn new(
        manager: Arc<SimpleNodeManager>,
        subscriptions: Arc<SubscriptionCache>,
        ns: u16,
        namespace: &str,
        writes: bool,
        wrote: Sender<Wrote>,
    ) -> Space {
        let mut space = Space {
            manager,
            subscriptions,
            ns,
            namespace: namespace.to_string(),
            writes,
            folders: HashSet::new(),
            vars: HashMap::new(),
            shapes: Arc::default(),
            quality: HashMap::new(),
            gateways: HashMap::new(),
            wrote,
        };
        let root = format!("{namespace}/");
        let name = namespace.rsplit('/').next().unwrap_or("CLASP").to_string();
        space.folder(&root, &name, &NodeId::objects_folder_id());
        space
    }

    /// How many variables are served.
    pub fn len(&self) -> usize {
        self.vars.len()
    }

    /// Values the router delivered, served at once (a burst together).
    pub fn take(&mut self, values: Vec<(String, Value)>) {
        let mut changed = Vec::new();
        for (address, value) in values {
            changed.extend(self.take_one(address, value));
        }
        self.publish(changed);
    }

    /// A client's write that reached the router: the variable holds it,
    /// widened as a value from the router would widen it.
    pub fn written(&mut self, address: &str, value: Value) {
        if self.vars.contains_key(address) {
            self.variable(address, value);
            self.publish(vec![address.to_string()]);
        }
    }

    /// The addresses whose served value or status changed.
    fn take_one(&mut self, address: String, value: Value) -> Vec<String> {
        let Some(rest) = address
            .strip_prefix(self.namespace.as_str())
            .and_then(|rest| rest.strip_prefix('/'))
        else {
            return Vec::new();
        };
        if rest.is_empty() || rest.split('/').any(str::is_empty) {
            return Vec::new();
        }
        // A gateway's own: its status and its points' quality.
        if let Some(at) = rest.split('/').position(|s| s.starts_with('_')) {
            let segments: Vec<&str> = rest.split('/').collect();
            let prefix = if at == 0 {
                self.namespace.clone()
            } else {
                format!("{}/{}", self.namespace, segments[..at].join("/"))
            };
            return match &segments[at..] {
                ["_status"] => self.gateway(prefix, &value),
                ["_quality", name @ ..] if !name.is_empty() => {
                    let point = format!("{prefix}/{}", name.join("/"));
                    match value {
                        Value::String(why) => self.quality.insert(point.clone(), why),
                        _ => self.quality.remove(&point),
                    };
                    vec![point]
                }
                _ => Vec::new(),
            };
        }
        self.variable(&address, value);
        vec![address]
    }

    /// A gateway's `_status`: the points under it that change status.
    fn gateway(&mut self, prefix: String, status: &Value) -> Vec<String> {
        let under = format!("{prefix}/");
        let points = |vars: &HashMap<String, Var>| {
            vars.keys()
                .filter(|a| a.starts_with(&under))
                .cloned()
                .collect()
        };
        let Value::Map(map) = status else {
            // Cleared: its points no longer go by it.
            return match self.gateways.remove(&prefix) {
                Some(_) => points(&self.vars),
                None => Vec::new(),
            };
        };
        let up = matches!(map.get("state"), Some(Value::String(s)) if s == "up");
        let doubtful = match map.get("doubtful") {
            Some(Value::Array(names)) => names
                .iter()
                .filter_map(|n| n.as_str().map(str::to_string))
                .collect(),
            _ => HashSet::new(),
        };
        // A gateway first heard of is news even when down: its points
        // may have been served before its status came.
        let known = self.gateways.contains_key(&prefix);
        let g = self.gateways.entry(prefix.clone()).or_default();
        if known && g.up == up && g.doubtful == doubtful {
            return Vec::new();
        }
        g.up = up;
        g.doubtful = doubtful;
        points(&self.vars)
    }

    /// The status a point is served with.
    fn status(&self, address: &str) -> StatusCode {
        let gateway = self
            .gateways
            .iter()
            .filter(|(prefix, _)| {
                address
                    .strip_prefix(prefix.as_str())
                    .is_some_and(|r| r.starts_with('/'))
            })
            .max_by_key(|(prefix, _)| prefix.len());
        if let Some((_, g)) = gateway {
            if !g.up {
                return StatusCode::UncertainLastUsableValue;
            }
        }
        if !self.quality.contains_key(address) {
            return StatusCode::Good;
        }
        let doubtful = gateway.is_some_and(|(prefix, g)| {
            address
                .strip_prefix(prefix.as_str())
                .and_then(|r| r.strip_prefix('/'))
                .is_some_and(|name| g.doubtful.contains(name))
        });
        if doubtful {
            StatusCode::Uncertain
        } else {
            StatusCode::Bad
        }
    }

    /// The variable at `address` holds `value`: made, with its folders,
    /// when it is new, and widened when the value needs it.
    fn variable(&mut self, address: &str, value: Value) {
        let wanted = Kind::of(&value);
        if let Some(var) = self.vars.get_mut(address) {
            let kind = match (var.kind, wanted) {
                (Some(k), Some(w)) => Some(k.with(w)),
                (k, w) => k.or(w),
            };
            if var.value != value {
                var.at = DateTime::now();
            }
            var.value = value;
            if kind != var.kind {
                var.kind = kind;
                self.retype(address, kind);
            }
            self.note_shape(address);
            return;
        }
        let parent = self.folders_for(address);
        let name = address.rsplit('/').next().unwrap_or(address).to_string();
        let id = self.id(address);
        let (data_type, rank) = data_type(wanted);
        // Its shape and callback first: a writable node without them
        // would take a write itself, never sending it to the router.
        self.vars.insert(
            address.to_string(),
            Var {
                kind: wanted,
                value,
                at: DateTime::now(),
            },
        );
        self.note_shape(address);
        if self.writes {
            self.manager
                .inner()
                .add_write_callback(id.clone(), self.on_write(address.to_string()));
        }
        {
            let space = self.manager.address_space();
            let mut space = space.write();
            let mut builder = VariableBuilder::new(&id, QualifiedName::new(self.ns, &name), &name)
                .data_type(data_type)
                .value_rank(rank)
                .value(Variant::Empty)
                .access_level(AccessLevel::CURRENT_READ)
                .user_access_level(AccessLevel::CURRENT_READ)
                .organized_by(parent)
                .has_type_definition(VariableTypeId::BaseDataVariableType);
            if self.writes {
                builder = builder.writable();
            }
            if !builder.insert(&mut *space) {
                warn!("{address}: a node with its id is served already");
            }
        }
    }

    fn note_shape(&self, address: &str) {
        let Some(var) = self.vars.get(address) else {
            return;
        };
        let mut shapes = self.shapes.lock().unwrap_or_else(|e| e.into_inner());
        match var.kind {
            Some(kind) => {
                // Text that held a map or a list; a null says nothing.
                let json =
                    kind == Kind::Text && !matches!(var.value, Value::String(_) | Value::Null);
                let json = json || shapes.get(address).is_some_and(|s| s.json);
                shapes.insert(address.to_string(), Shape { kind, json });
            }
            None => {
                shapes.remove(address);
            }
        }
    }

    /// The variable's type follows its widened kind.
    fn retype(&self, address: &str, kind: Option<Kind>) {
        let (data_type, rank) = data_type(kind);
        let space = self.manager.address_space();
        let mut space = space.write();
        if let Some(NodeType::Variable(v)) = space.find_mut(&self.id(address)) {
            v.set_data_type(data_type);
            v.set_value_rank(rank);
        }
    }

    /// The folders on the way to `address`, made as needed; the last.
    fn folders_for(&mut self, address: &str) -> NodeId {
        let rest = &address[self.namespace.len() + 1..];
        let mut parent = self.id(&format!("{}/", self.namespace));
        let mut at = self.namespace.clone();
        let segments: Vec<&str> = rest.split('/').collect();
        for segment in &segments[..segments.len() - 1] {
            at = format!("{at}/{segment}");
            let folder = format!("{at}/");
            if !self.folders.contains(&folder) {
                self.folder(&folder, segment, &parent);
            }
            parent = self.id(&folder);
        }
        parent
    }

    fn folder(&mut self, folder: &str, name: &str, parent: &NodeId) {
        let id = self.id(folder);
        let space = self.manager.address_space();
        space
            .write()
            .add_folder(&id, QualifiedName::new(self.ns, name), name, parent);
        self.folders.insert(folder.to_string());
    }

    fn id(&self, address: &str) -> NodeId {
        NodeId::new(self.ns, address)
    }

    /// Serve the values and status of `addresses`, notifying subscribers.
    fn publish(&self, addresses: Vec<String>) {
        let updates: Vec<(NodeId, DataValue)> = addresses
            .iter()
            .filter_map(|address| {
                let var = self.vars.get(address)?;
                let data = DataValue {
                    value: Some(to_variant(var.kind, &var.value)),
                    status: Some(self.status(address)),
                    source_timestamp: Some(var.at),
                    source_picoseconds: None,
                    server_timestamp: Some(DateTime::now()),
                    server_picoseconds: None,
                };
                Some((self.id(address), data))
            })
            .collect();
        if updates.is_empty() {
            return;
        }
        if let Err(e) = self.manager.set_values(
            &self.subscriptions,
            updates.iter().map(|(id, data)| (id, None, data.clone())),
        ) {
            warn!("{}: serving values: {e}", self.namespace);
        }
    }

    /// The callback a client's write to `address` comes through: checked,
    /// then sent to the router; the variable holds it once that is done.
    fn on_write(
        &self,
        address: String,
    ) -> impl Fn(DataValue, &NumericRange) -> StatusCode + Send + Sync + 'static {
        let shapes = Arc::clone(&self.shapes);
        let wrote = self.wrote.clone();
        move |data, range| {
            let refuse = |status: StatusCode, why: &str| {
                // Counted when there is room; the client is told anyway.
                let _ = wrote.try_send(Wrote::Refused(address.clone(), why.to_string()));
                status
            };
            if !matches!(range, NumericRange::None) {
                return refuse(
                    StatusCode::BadIndexRangeInvalid,
                    "a part of a value is not written",
                );
            }
            let shape = shapes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&address)
                .copied();
            let value = match written(shape, data.value.as_ref()) {
                Ok(value) => value,
                Err((status, why)) => return refuse(status, why),
            };
            match wrote.try_send(Wrote::Value(address.clone(), value)) {
                Ok(()) => StatusCode::Good,
                Err(TrySendError::Full(_)) => StatusCode::BadResourceUnavailable,
                Err(TrySendError::Closed(_)) => StatusCode::BadServerHalted,
            }
        }
    }
}

/// The CLASP value a client's write gives a variable of `shape`, or the
/// status it is refused with and why.
fn written(
    shape: Option<Shape>,
    variant: Option<&Variant>,
) -> Result<Value, (StatusCode, &'static str)> {
    const MISMATCH: (StatusCode, &str) = (StatusCode::BadTypeMismatch, "not a value of its type");
    let variant = variant.ok_or(MISMATCH)?;
    let value = from_variant(variant).map_err(|_| MISMATCH)?;
    if matches!(value, Value::Null) {
        return Err((
            StatusCode::BadTypeMismatch,
            "a client does not clear a param",
        ));
    }
    // The server checks the element type, not whether it is a list.
    if let Some(shape) = shape {
        let list = matches!(
            shape.kind,
            Kind::Ints | Kind::Floats | Kind::Bools | Kind::Texts
        );
        if list != matches!(variant, Variant::Array(_)) {
            return Err(MISMATCH);
        }
    }
    match (shape, value) {
        (Some(Shape { json: true, .. }), Value::String(text)) => {
            serde_json::from_str(&text).map_err(|_| MISMATCH)
        }
        (
            Some(Shape {
                kind: Kind::Float, ..
            }),
            Value::Int(n),
        ) => Ok(Value::Float(n as f64)),
        (
            Some(Shape {
                kind: Kind::Int, ..
            }),
            Value::Float(f),
        ) if f.fract() == 0.0 && f.abs() < 9.007_199_254_740_992e15 => Ok(Value::Int(f as i64)),
        (_, value) => Ok(value),
    }
}

/// A variable's DataType and ValueRank for its kind.
fn data_type(kind: Option<Kind>) -> (DataTypeId, i32) {
    match kind {
        None => (DataTypeId::BaseDataType, -2),
        Some(Kind::Int) | Some(Kind::Float) => (DataTypeId::Double, -1),
        Some(Kind::Bool) => (DataTypeId::Boolean, -1),
        Some(Kind::Text) => (DataTypeId::String, -1),
        Some(Kind::Bytes) => (DataTypeId::ByteString, -1),
        Some(Kind::Ints) | Some(Kind::Floats) => (DataTypeId::Double, 1),
        Some(Kind::Bools) => (DataTypeId::Boolean, 1),
        Some(Kind::Texts) => (DataTypeId::String, 1),
    }
}

/// `value` as a variable of `kind` holds it.
fn to_variant(kind: Option<Kind>, value: &Value) -> Variant {
    let float = |v: &Value| v.as_f64().unwrap_or(f64::NAN);
    let items = |v: &Value| match v {
        Value::Array(items) => items.clone(),
        _ => Vec::new(),
    };
    let json = |v: &Value| Variant::from(serde_json::to_string(v).unwrap_or_default());
    match (kind, value) {
        (_, Value::Null) | (None, _) => Variant::Empty,
        (Some(Kind::Int | Kind::Float), v) => Variant::Double(float(v)),
        (Some(Kind::Bool), Value::Bool(b)) => Variant::Boolean(*b),
        (Some(Kind::Text), Value::String(s)) => Variant::from(s.as_str()),
        (Some(Kind::Bytes), Value::Bytes(b)) => {
            Variant::from(ua::types::ByteString::from(b.clone()))
        }
        (Some(Kind::Ints | Kind::Floats), v) => {
            Variant::from(items(v).iter().map(float).collect::<Vec<f64>>())
        }
        (Some(Kind::Bools), v) => Variant::from(
            items(v)
                .iter()
                .map(|b| b.as_bool().unwrap_or(false))
                .collect::<Vec<bool>>(),
        ),
        (Some(Kind::Texts), v) => Variant::from(
            items(v)
                .iter()
                .map(|s| s.as_str().unwrap_or_default().to_string())
                .collect::<Vec<String>>(),
        ),
        (Some(_), v) => json(v),
    }
}

#[cfg(test)]
#[path = "space_tests.rs"]
mod tests;
