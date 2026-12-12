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

    /// Name of this relay deployment, written into the signed tokens it
    /// issues (`--token-signing-key`) and required in the signed tokens it
    /// accepts, so relays that share a key do not take each other's tokens.
    #[arg(long = "token-audience", value_name = "NAME")]
    pub token_audience: Option<String>,

    /// Turn off /auth/guest, which gives a token to anyone who asks.
    #[arg(long = "no-guest")]
    pub no_guest: bool,

    /// Turn off /auth/register. Existing users can still log in.
    #[arg(long = "no-register")]
    pub no_register: bool,
}

impl AuthArgs {
    /// Refuse an auth server that would hand out tokens with no app config
    /// to scope them: /auth/guest and /auth/register give a token to anyone.
    pub fn check(
        &self,
        auth_port: Option<u16>,
        has_app_config: bool,
        token_ttl: u64,
    ) -> Result<(), String> {
        if auth_port.is_some() && token_ttl == 0 {
            return Err("--token-ttl must be at least 1 second: every token expires".to_string());
        }
        if auth_port.is_none() || has_app_config || (self.no_guest && self.no_register) {
            return Ok(());
        }
        Err(
            "--auth-port serves /auth/guest and /auth/register, which give a token \
             to anyone; their scopes come from the scope templates of an app config. \
             Pass --app-config, or turn both endpoints off with --no-guest --no-register."
                .to_string(),
        )
    }
}
