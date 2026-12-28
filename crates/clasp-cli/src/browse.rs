//! `clasp bridge --browse`: look through a device for points (an OPC UA
//! server's nodes, a Logix controller's tags, a BACnet device's objects,
//! the meters on an M-Bus and their records, the nodes on a CANopen bus
//! and their objects, the OPC UA PubSub publishers heard and their data
//! sets) and print what is there, or the variables as a points CSV.
//! Connects to the device only, never to the router.

use anyhow::{bail, Result};
use clasp_bridge::BridgeSpec;
use clasp_bridge_host::industrial::{self, Found};
use colored::Colorize;

/// Look under `at` (the device's top when empty) and print what is there.
pub async fn run(spec: &BridgeSpec, at: &str, as_csv: bool) -> Result<()> {
    if !industrial::browses(&spec.protocol) {
        bail!(
            "the {} bridge cannot look through its device; OPC UA, Logix, ADS, BACnet, IEC 61850, M-Bus, CANopen, OPC UA PubSub and GOOSE can",
            spec.protocol
        );
    }
    let at = Some(at.trim()).filter(|a| !a.is_empty());
    let browsed = industrial::browse(spec, at)
        .await
        .map_err(anyhow::Error::msg)?;
    if as_csv {
        print!("{}", industrial::points_csv(&browsed.found));
        return Ok(());
    }
    let at = if browsed.at.is_empty() {
        "the top"
    } else {
        browsed.at.as_str()
    };
    println!("{} {}", "Under".dimmed(), at.cyan());
    if browsed.found.is_empty() {
        println!("  nothing here");
    }
    for f in &browsed.found {
        println!("{}", line(f));
    }
    if browsed.more {
        println!("{}", "  and more: only the first 1000 are shown".yellow());
    }
    // PubSub has no points: what is heard is what it publishes.
    let hint = if spec.protocol == "opcua-pubsub" {
        "Open one with --browse '<source>'; every field heard is published, under the namespace."
    } else {
        "Open one with --browse '<source>'; add --as-csv for the variables as points."
    };
    println!("{}", hint.dimmed());
    Ok(())
}

/// One thing found, on one line: its name, what it is, and its source.
fn line(f: &Found) -> String {
    let name = f.label.as_deref().unwrap_or(&f.name);
    if f.class != "variable" {
        return format!(
            "  {:<28} {:<10} {}",
            format!("{name}/").green(),
            f.class,
            f.source.dimmed()
        );
    }
    let value = f
        .value
        .as_ref()
        .and_then(|v| serde_json::to_string(v).ok())
        .unwrap_or_default();
    let unit = f.unit.as_deref().unwrap_or("");
    let range = f
        .range
        .map(|[lo, hi]| format!("{lo} to {hi}"))
        .unwrap_or_default();
    let access = match (f.readable, f.writable) {
        (true, true) => "read, write",
        (false, true) => "write",
        (true, false) => "read",
        (false, false) => "none",
    };
    format!(
        "  {:<28} {:<10} {:<14} {:<6} {:<12} {:<11} {}",
        name,
        f.data_type.as_deref().unwrap_or(""),
        value,
        unit,
        range,
        access,
        f.source.dimmed()
    )
}
