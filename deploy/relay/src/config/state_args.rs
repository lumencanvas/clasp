//! Limits on the parameter store.

use clap::Args;
use clasp_core::state::StateStoreConfig;

/// How much parameter state the relay holds.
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
}

impl Default for StateLimitArgs {
    fn default() -> Self {
        Self {
            max_params: 100_000,
            max_bytes: 256 * 1024 * 1024,
        }
    }
}

impl StateLimitArgs {
    /// Set `config`'s limits from these flags.
    pub fn apply(&self, config: &mut StateStoreConfig) {
        config.max_params = (self.max_params > 0).then_some(self.max_params);
        config.max_bytes = (self.max_bytes > 0).then_some(self.max_bytes as usize);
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
        }
        .apply(&mut config);
        assert_eq!(config.max_params, None);
        assert_eq!(config.max_bytes, None);
    }
}
