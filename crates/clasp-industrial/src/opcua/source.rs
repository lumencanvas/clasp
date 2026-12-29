//! A point's `source` on an OPC UA server: a node id, as OPC UA writes
//! them (`ns=2;s=Line1.Temp`, `i=2258`, `ns=3;g=...`, `ns=1;b=...`), or
//! with the namespace by its URI (`nsu=urn:plant:line1;s=Temp`), which
//! stays right when a server renumbers its namespaces.

use std::str::FromStr;
use ua::types::{ExpandedNodeId, NodeId};

use crate::datatype::Kind;
use crate::driver::Sources;
use crate::point::{Access, PointConfig};

/// A node, its namespace given by index or by URI.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// The namespace URI, when the source names one; `node`'s index is
    /// then filled in from the server's namespace table at connect.
    pub uri: Option<String>,
    pub node: NodeId,
}

pub fn parse(text: &str) -> Result<Source, String> {
    let text = text.trim();
    let bad = || format!("{text:?} is not a node id such as ns=2;s=Line1.Temp or i=2258");
    if text.starts_with("nsu=") {
        let expanded = ExpandedNodeId::from_str(text).map_err(|_| bad())?;
        let uri = expanded.namespace_uri.value().clone().ok_or_else(bad)?;
        return Ok(Source {
            uri: Some(uri),
            node: expanded.node_id,
        });
    }
    let node = NodeId::from_str(text).map_err(|_| bad())?;
    Ok(Source { uri: None, node })
}

/// How the OPC UA gateway reads points: a node id each, typed by the
/// server, so a `type` is optional and a byte order means nothing.
pub struct OpcUaSources;

impl Sources for OpcUaSources {
    fn resolve(
        &self,
        point: &PointConfig,
        kind: Option<Kind>,
        _access: Access,
    ) -> Result<Option<Kind>, String> {
        parse(&point.source)?;
        if point.order.is_some() {
            return Err("an OPC UA value is typed by the server, so it takes no order".into());
        }
        if let Some(kind @ (Kind::Bcd16 | Kind::Bcd32)) = kind {
            return Err(format!("{} is for register devices", kind.name()));
        }
        Ok(kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ua::types::Identifier;

    #[test]
    fn node_ids_parse_by_index_or_uri() {
        assert_eq!(
            parse("ns=2;s=Line1.Temp"),
            Ok(Source {
                uri: None,
                node: NodeId::new(2, "Line1.Temp"),
            })
        );
        assert_eq!(parse(" i=2258 ").unwrap().node, NodeId::new(0, 2258u32));
        let by_uri = parse("nsu=urn:plant:line1;s=Temp").unwrap();
        assert_eq!(by_uri.uri.as_deref(), Some("urn:plant:line1"));
        assert_eq!(by_uri.node, NodeId::new(0, "Temp"));
        let guid = parse("ns=4;g=72962b91-fa75-4ae6-8d28-b404dc7daf63").unwrap();
        assert_eq!(guid.node.namespace, 4);
        assert!(matches!(guid.node.identifier, Identifier::Guid(_)));
        let opaque = parse("ns=1;b=M/RbKBsRVkePCePcx24oRA==").unwrap();
        assert!(matches!(opaque.node.identifier, Identifier::ByteString(_)));
        assert!(parse("Line1.Temp").unwrap_err().contains("ns=2;s="));
        assert!(parse("ns=x;s=Temp").is_err());
    }

    #[test]
    fn a_point_takes_no_order_and_no_bcd() {
        let point = |order: Option<&str>| PointConfig {
            name: "t".into(),
            source: "ns=2;s=T".into(),
            order: order.map(String::from),
            ..Default::default()
        };
        let s = OpcUaSources;
        assert_eq!(s.resolve(&point(None), None, Access::Read), Ok(None));
        assert_eq!(
            s.resolve(&point(None), Some(Kind::Float32), Access::Read),
            Ok(Some(Kind::Float32))
        );
        assert!(s.resolve(&point(Some("CDAB")), None, Access::Read).is_err());
        assert!(s
            .resolve(&point(None), Some(Kind::Bcd16), Access::Read)
            .is_err());
    }
}
