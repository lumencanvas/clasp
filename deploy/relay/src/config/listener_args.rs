//! Which listeners an authenticated relay may open, and how.

use clap::Args;

#[derive(Args, Debug, Clone, Default)]
pub struct ListenerArgs {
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
