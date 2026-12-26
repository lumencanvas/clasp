//! Which listeners the relay opens, and where. The admin API, health and
//! metrics listen on 127.0.0.1 unless told otherwise; the protocol and auth
//! ports use `--host`.

use clap::Args;
use std::net::{IpAddr, Ipv4Addr};

const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

#[derive(Args, Debug, Clone)]
pub struct ListenerArgs {
    /// Port of the admin API: entity registry (/api/entities), journal
    /// queries (/api/journal) and token revocation (/auth/revoke). Needs
    /// --auth-port. Without it these APIs are not served.
    #[arg(long, value_name = "PORT")]
    pub admin_port: Option<u16>,

    /// Address the admin API listens on.
    #[arg(long, value_name = "ADDR", default_value_t = LOCALHOST)]
    pub admin_host: IpAddr,

    /// Address /healthz and /readyz listen on (--health-port). In a
    /// container probed from outside, such as by a proxy, use 0.0.0.0.
    #[arg(long, value_name = "ADDR", default_value_t = LOCALHOST)]
    pub health_host: IpAddr,

    /// Address /metrics listens on (--metrics-port).
    #[arg(long, value_name = "ADDR", default_value_t = LOCALHOST)]
    pub metrics_host: IpAddr,

    /// Serve MQTT without TLS on an authenticated relay without a warning.
    /// MQTT clients send their token as the password, so without TLS anyone
    /// on the path reads it. Give --mqtt-tls with --cert and --key to serve
    /// MQTT over TLS instead.
    #[arg(long)]
    pub allow_plaintext_mqtt: bool,

    /// Serve OSC on an authenticated relay without a warning. OSC has no
    /// authentication: anyone who can reach the port reads and writes the
    /// OSC namespace without a token.
    #[arg(long)]
    pub allow_unauthenticated_osc: bool,

    /// On an authenticated relay, let MQTT clients that give no password
    /// connect, with read and write on the MQTT namespace (--mqtt-namespace),
    /// as 4.5 let every MQTT client in. A client that gives a password is
    /// still held to its token. Narrow it with --mqtt-anonymous-scopes.
    #[arg(long)]
    pub allow_anonymous_mqtt: bool,

    /// The scopes of MQTT clients that give no password, comma separated,
    /// such as read:/mqtt/sensors/**,write:/mqtt/sensors/**. Implies
    /// --allow-anonymous-mqtt.
    #[arg(long, value_name = "SCOPES")]
    pub mqtt_anonymous_scopes: Option<String>,

    /// Announce the relay on the local network over mDNS as
    /// `_clasp._tcp`, so apps that browse for it find it without an
    /// address. Needs a relay built with the `announce` feature.
    #[arg(long)]
    pub announce: bool,
}

impl Default for ListenerArgs {
    fn default() -> Self {
        Self {
            admin_port: None,
            admin_host: LOCALHOST,
            health_host: LOCALHOST,
            metrics_host: LOCALHOST,
            allow_plaintext_mqtt: false,
            allow_unauthenticated_osc: false,
            allow_anonymous_mqtt: false,
            mqtt_anonymous_scopes: None,
            announce: false,
        }
    }
}

impl ListenerArgs {
    /// The scopes of MQTT clients that give no password, if they are let
    /// in: --mqtt-anonymous-scopes, or with --allow-anonymous-mqtt alone
    /// read and write on `namespace`.
    pub fn anonymous_mqtt_scopes(&self, namespace: &str) -> Option<Vec<String>> {
        if let Some(scopes) = &self.mqtt_anonymous_scopes {
            return Some(scopes.split(',').map(|s| s.trim().to_string()).collect());
        }
        let namespace = namespace.trim_end_matches('/');
        self.allow_anonymous_mqtt
            .then(|| vec![format!("read:{namespace}/**"), format!("write:{namespace}/**")])
    }

    /// Refuse listeners that cannot work. MQTT without TLS and OSC on an
    /// authenticated relay are served as in 4.5, with a warning (see
    /// `legacy.rs`).
    pub fn check(&self, authenticated: bool) -> Result<(), String> {
        if self.admin_port.is_some() && !authenticated {
            return Err(
                "--admin-port needs --auth-port: the admin API takes the admin token".to_string(),
            );
        }
        Ok(())
    }
}
