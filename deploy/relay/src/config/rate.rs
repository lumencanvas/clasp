//! Per-client rate limit flags.

use clap::Args;

/// Per-client rate limit. On in open and authenticated mode alike.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub struct RateArgs {
    /// Operations per second a client may send on average (0 = no limit).
    /// A BUNDLE counts each message it carries; MQTT and OSC clients are
    /// held to it too. Past it, a client's messages are dropped and it gets
    /// one ERROR 429.
    #[arg(long = "rate-limit", default_value = "1000")]
    pub per_second: u32,

    /// Operations a client may send at once above --rate-limit
    /// (0 = twice the rate).
    #[arg(long = "rate-burst", default_value = "0")]
    pub burst: u32,
}

impl Default for RateArgs {
    fn default() -> Self {
        Self {
            per_second: 1000,
            burst: 0,
        }
    }
}
