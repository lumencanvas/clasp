//! What the program hosting the console says about itself: its
//! listeners, which features it was built with and turned on, and its
//! settings, secrets removed. A relay fills it in from its flags; a router
//! embedded in an application gives what it knows.

use serde::Serialize;

#[derive(Clone, Debug, Default, Serialize)]
pub struct HostInfo {
    /// Such as `clasp-relay`.
    pub product: String,
    pub version: String,
    pub listeners: Vec<Listener>,
    pub features: Vec<Feature>,
    pub settings: Vec<Setting>,
    /// The command line that reproduces this configuration, secrets
    /// replaced, so the console never holds settings hostage.
    pub command_line: Option<String>,
    /// Things an operator should look at, such as an open port without
    /// sign-in.
    pub notes: Vec<Note>,
    /// What this host has turned on, by key, so the console shows the pages
    /// that apply and says how to turn on the rest. Keys the console knows:
    /// `auth` (token sign-in), `signing_key`, `caps`, `registry`,
    /// `app_config`, `rules`, `lenses`, `journal`, `persist`, `replay` (the
    /// event log), `federation`, `cluster` (a shared signal bus), `tls`,
    /// `metrics`, `mqtt`, `osc`, `quic`, `websocket`, `rendezvous`,
    /// `announce`. A key that is absent is off.
    pub capabilities: Vec<String>,
}

/// One way in.
#[derive(Clone, Debug, Serialize)]
pub struct Listener {
    /// Such as `WebSocket`, `MQTT`, `Health`.
    pub name: String,
    /// `tcp` or `udp`.
    pub protocol: String,
    pub address: String,
    /// What a client must hold to use it, in plain words.
    pub protected_by: String,
}

/// A capability that can be built in and turned on.
#[derive(Clone, Debug, Serialize)]
pub struct Feature {
    pub name: String,
    pub description: String,
    /// Built into this binary.
    pub compiled: bool,
    /// Turned on in this run.
    pub enabled: bool,
    /// The flag that turns it on, if one does.
    pub flag: Option<String>,
}

/// One setting and its value.
#[derive(Clone, Debug, Serialize)]
pub struct Setting {
    /// The group it is shown in, such as `Sessions`.
    pub section: String,
    /// What it does, in plain words.
    pub label: String,
    pub flag: String,
    /// The value in effect, or `(hidden)` for a secret.
    pub value: String,
    /// Whether it differs from the default.
    pub changed: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Note {
    /// `warn` or `info`.
    pub level: String,
    pub title: String,
    pub detail: String,
}

impl Note {
    pub fn warn(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            level: "warn".to_string(),
            title: title.into(),
            detail: detail.into(),
        }
    }
}

/// A LensVM transform the host loaded: the first lens whose pattern
/// matches a write transforms it.
#[derive(Clone, Debug, Serialize)]
pub struct Lens {
    /// The addresses it applies to.
    pub pattern: String,
    /// The WebAssembly module, as the lenses file names it.
    pub module: String,
    /// The names of the settings it was given. Their values may be secret
    /// and are not shown.
    pub settings: Vec<String>,
}
