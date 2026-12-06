//! Every rules file shown in the docs parses.
//!
//! The docs describe the format users write; this keeps the parser and the
//! examples from drifting apart again.

use std::path::Path;

/// The ```json blocks of `doc` that are whole rules files.
fn rules_files(doc: &str) -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(doc);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{doc}: {e}"));
    let mut blocks = Vec::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        match (&mut current, line.trim_start()) {
            (None, l) if l.starts_with("```json") => current = Some(String::new()),
            (Some(block), l) if l.starts_with("```") => {
                if block.contains("\"rules\"") {
                    blocks.push(block.clone());
                }
                current = None;
            }
            (Some(block), _) => {
                block.push_str(line);
                block.push('\n');
            }
            _ => {}
        }
    }
    blocks
}

#[test]
fn the_rules_files_in_the_docs_parse() {
    let mut checked = 0;
    for doc in [
        "docs/server/rules.md",
        "docs/reference/rules-schema.md",
        "docs/reference/llm-reference.md",
    ] {
        for block in rules_files(doc) {
            // Skeletons with `{ ... }` or empty placeholders are not files.
            if block.contains("...") || block.contains("\"trigger\": {}") {
                continue;
            }
            if let Err(e) = clasp_rules::parse_rules_file(&block) {
                panic!("{doc}: {e}\n{block}");
            }
            checked += 1;
        }
    }
    assert!(checked >= 3, "found only {checked} rules files in the docs");
}
