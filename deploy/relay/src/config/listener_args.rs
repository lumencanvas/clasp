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

    /// Serve MQTT without TLS on an authenticated relay. MQTT clients send
    /// their token as the password, so without TLS anyone on the path reads
    /// it. Give --cert and --key to serve MQTT over TLS instead.
    #[arg(long)]
    pub allow_plaintext_mqtt: bool,

    /// Serve OSC on an authenticated relay. OSC has no authentication:
    /// anyone who can reach the port reads and writes the OSC namespace
    /// without a token.
    #[arg(long)]
    pub allow_unauthenticated_osc: bool,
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
        }
    }
}

impl ListenerArgs {
    /// Refuse listeners that would bypass authentication on a relay that
    /// requires it.
    pub fn check(
        &self,
        authenticated: bool,
        mqtt_port: Option<u16>,
        mqtt_tls: bool,
        osc_port: Option<u16>,
    ) -> Result<(), String> {
        if self.admin_port.is_some() && !authenticated {
            return Err(
                "--admin-port needs --auth-port: the admin API takes the admin token".to_string(),
            );
        }
        if !authenticated {
            return Ok(());
        }
        if mqtt_port.is_some() && !mqtt_tls && !self.allow_plaintext_mqtt {
            return Err(
                "--mqtt-port on an authenticated relay sends tokens in the clear: \
                 give --cert and --key for MQTT over TLS, or --allow-plaintext-mqtt"
                    .to_string(),
            );
        }
        if osc_port.is_some() && !self.allow_unauthenticated_osc {
            return Err(
                "--osc-port on an authenticated relay lets anyone read and write \
                 the OSC namespace without a token: add --allow-unauthenticated-osc \
                 to accept that"
                    .to_string(),
            );
        }
        Ok(())
    }
}
