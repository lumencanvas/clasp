//! Small helpers over roxmltree for MTConnect documents, whose namespace
//! changes with every version: elements are matched by local name.

use roxmltree::{Document, Node};

use crate::error::Error;

/// Parse `text` as a document whose root is `root`, or the agent's error
/// document.
pub fn document<'a>(text: &'a str, root: &str) -> Result<Document<'a>, Error> {
    let doc = Document::parse(text).map_err(|e| Error::Document(e.to_string()))?;
    let top = doc.root_element();
    match top.tag_name().name() {
        name if name == root => Ok(doc),
        "MTConnectError" => Err(agent_error(top)),
        other => Err(Error::Document(format!("a {other} document, not {root}"))),
    }
}

/// The first of an error document's errors.
fn agent_error(top: Node) -> Error {
    let error = top
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "Error");
    match error {
        Some(e) => Error::Agent {
            code: e.attribute("errorCode").unwrap_or("UNKNOWN").to_string(),
            text: e.text().unwrap_or_default().trim().to_string(),
        },
        None => Error::Agent {
            code: "UNKNOWN".into(),
            text: String::new(),
        },
    }
}

/// The first child element named `name`.
pub fn child<'a, 'b>(node: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
}

/// A number attribute that must be there.
pub fn number(node: Node, attribute: &str) -> Result<u64, Error> {
    node.attribute(attribute)
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| Error::Document(format!("no {attribute} in the header")))
}
