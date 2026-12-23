//! Settings of the auth server on `--auth-port`.

use crate::auth::Cidr;
use clap::Args;

/// Default `--entity-token-max-age`: 30 days.
pub const DEFAULT_ENTITY_TOKEN_MAX_AGE: u64 = 30 * 24 * 3600;

#[derive(Args, Debug, Clone)]
pub struct AuthArgs {
    /// Address or CIDR block of a reverse proxy in front of the auth port
    /// (repeatable). Requests from it are counted against the client its
    /// X-Forwarded-For names instead of against the proxy, so one client
    /// cannot lock out everyone behind it. Without it the header is
    /// ignored.
    #[arg(long = "trusted-proxy", value_name = "CIDR")]
    pub trusted_proxies: Vec<Cidr>,

    /// Name of this relay deployment, written into the signed tokens it
    /// issues (`--token-signing-key`) and required in the signed and entity
    /// tokens it accepts, so a token for one deployment is refused by
    /// another.
    #[arg(long = "token-audience", value_name = "NAME")]
    pub token_audience: Option<String>,

    /// Oldest entity token (`ent_`) accepted, in seconds. Entity tokens are
    /// minted offline and carry only when they were made.
    #[arg(long = "entity-token-max-age", value_name = "SECS", default_value_t = DEFAULT_ENTITY_TOKEN_MAX_AGE)]
    pub entity_token_max_age: u64,

    /// Turn off /auth/guest, which gives a token to anyone who asks.
    #[arg(long = "no-guest")]
    pub no_guest: bool,

    /// Turn off /auth/register. Existing users can still log in.
    #[arg(long = "no-register")]
    pub no_register: bool,
}

impl Default for AuthArgs {
    fn default() -> Self {
        Self {
            trusted_proxies: Vec::new(),
            token_audience: None,
            entity_token_max_age: DEFAULT_ENTITY_TOKEN_MAX_AGE,
            no_guest: false,
            no_register: false,
        }
    }
}

impl AuthArgs {
    /// Refuse values that cannot work. `--auth-port` without an app config
    /// and `--token-ttl 0` are read the 4.5 way instead (see `legacy.rs`).
    pub fn check(&self) -> Result<(), String> {
        if self.entity_token_max_age == 0 {
            return Err("--entity-token-max-age must be at least 1 second".to_string());
        }
        Ok(())
    }
}
