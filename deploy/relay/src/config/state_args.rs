//! Limits on the parameter store, and how much of it a new session is sent.

use std::time::Duration;

use clap::Args;
use clasp_core::state::StateStoreConfig;
use clasp_router::WelcomeSnapshot;

/// How much parameter state the relay holds, and sends after WELCOME.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub struct StateLimitArgs {
    /// Most params held (0 = no limit). Past it, a param is evicted from the
    /// namespace (first address segment) holding the most bytes, least
    /// recently used first. Applies with --no-ttl too.
    #[arg(long = "max-params", default_value = "100000")]
    pub max_params: usize,

    /// Most bytes the params hold, as an estimate of their memory (0 = no
    /// limit): a number of bytes or a size with a K, M or G suffix (powers
    /// of 1024). Eviction as for --max-params; a single value larger than
    /// this is refused.
    #[arg(long = "max-state-bytes", default_value = "256M", value_parser = super::parse_size)]
    pub max_bytes: u64,

    /// What a new session is sent after WELCOME: `full` (every param it may
    /// read) or `empty` (params come through its subscriptions; connecting
    /// then costs nothing in proportion to the state). Default: `empty` with
    /// --nats-url, where each pod's snapshot held only what that pod had
    /// seen, else `full`.
    #[arg(long = "welcome-snapshot", value_parser = ["full", "empty"])]
    pub welcome_snapshot: Option<String>,

    /// Replicas of each param bucket with --state-backend kv: 1 on a single
    /// NATS server, 3 on a three-server cluster.
    #[arg(long = "kv-replicas", default_value = "1")]
    pub kv_replicas: usize,

    /// With --state-backend kv, seconds a param no subscriber on this relay
    /// needs stays in its memory after it was last set or read in from the
    /// buckets (0 keeps every param). The buckets hold it: a subscriber or
    /// GET that needs it later reads it back.
    #[arg(long = "param-cache-keep", default_value = "30")]
    pub param_cache_keep: u64,
}

impl Default for StateLimitArgs {
    fn default() -> Self {
        Self {
            max_params: 100_000,
            max_bytes: 256 * 1024 * 1024,
            welcome_snapshot: None,
            kv_replicas: 1,
            param_cache_keep: 30,
        }
    }
}

impl StateLimitArgs {
    /// Set `config`'s limits from these flags.
    pub fn apply(&self, config: &mut StateStoreConfig) {
        config.max_params = (self.max_params > 0).then_some(self.max_params);
        config.max_bytes = (self.max_bytes > 0).then_some(self.max_bytes as usize);
    }

    /// How long --param-cache-keep keeps an unneeded param; `None` keeps
    /// every param.
    pub fn param_cache_keep(&self) -> Option<Duration> {
        (self.param_cache_keep > 0).then(|| Duration::from_secs(self.param_cache_keep))
    }

    /// The snapshot after WELCOME: as --welcome-snapshot says, else empty in
    /// a cluster and full on a single relay.
    pub fn welcome_snapshot(&self, cluster: bool) -> WelcomeSnapshot {
        match self.welcome_snapshot.as_deref() {
            Some("full") => WelcomeSnapshot::Full,
            Some(_) => WelcomeSnapshot::Empty,
            None if cluster => WelcomeSnapshot::Empty,
            None => WelcomeSnapshot::Full,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_means_no_limit() {
        let mut config = StateStoreConfig::unlimited();
        StateLimitArgs::default().apply(&mut config);
        assert_eq!(config.max_params, Some(100_000));
        assert_eq!(config.max_bytes, Some(256 * 1024 * 1024));
        StateLimitArgs {
            max_params: 0,
            max_bytes: 0,
            welcome_snapshot: None,
            kv_replicas: 1,
            param_cache_keep: 30,
        }
        .apply(&mut config);
        assert_eq!(config.max_params, None);
        assert_eq!(config.max_bytes, None);
    }

    #[test]
    fn a_param_cache_keep_of_zero_keeps_every_param() {
        let args = |secs| StateLimitArgs {
            param_cache_keep: secs,
            ..StateLimitArgs::default()
        };
        assert_eq!(args(0).param_cache_keep(), None);
        assert_eq!(args(30).param_cache_keep(), Some(Duration::from_secs(30)));
    }

    #[test]
    fn the_welcome_snapshot_is_empty_in_a_cluster_unless_asked_for() {
        let args = |flag: Option<&str>| StateLimitArgs {
            welcome_snapshot: flag.map(str::to_string),
            ..StateLimitArgs::default()
        };
        assert_eq!(args(None).welcome_snapshot(false), WelcomeSnapshot::Full);
        assert_eq!(args(None).welcome_snapshot(true), WelcomeSnapshot::Empty);
        assert_eq!(
            args(Some("full")).welcome_snapshot(true),
            WelcomeSnapshot::Full
        );
        assert_eq!(
            args(Some("empty")).welcome_snapshot(false),
            WelcomeSnapshot::Empty
        );
    }
}
