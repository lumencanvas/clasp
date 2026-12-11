//! Settings of the auth server on `--auth-port`.

use crate::auth::Cidr;
use clap::Args;

#[derive(Args, Debug, Clone, Default)]
pub struct AuthArgs {
    /// Address or CIDR block of a reverse proxy in front of the auth port
    /// (repeatable). Requests from it are counted against the client its
    /// X-Forwarded-For names instead of against the proxy, so one client
    /// cannot lock out everyone behind it. Without it the header is
    /// ignored.
    #[arg(long = "trusted-proxy", value_name = "CIDR")]
    pub trusted_proxies: Vec<Cidr>,
}
