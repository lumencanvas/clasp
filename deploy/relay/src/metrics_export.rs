//! The Prometheus recorder behind `--metrics-port`.
//!
//! Histograms are exported with buckets, not as summaries, so a cluster's
//! pods can be summed and any quantile computed from the sum.

use metrics_exporter_prometheus::{BuildError, Matcher, PrometheusBuilder, PrometheusHandle};

/// Seconds: from 50 microseconds to 10 seconds.
const SECONDS: &[f64] = &[
    0.00005, 0.0001, 0.00025, 0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0,
    2.5, 5.0, 10.0,
];

/// Subscribers reached by one fan-out.
const FANOUT: &[f64] = &[
    0.0, 1.0, 2.0, 5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0, 5000.0, 10000.0,
    50000.0,
];

static HANDLE: std::sync::OnceLock<PrometheusHandle> = std::sync::OnceLock::new();

/// Install the recorder for this process.
pub fn install() -> anyhow::Result<PrometheusHandle> {
    let handle = builder()?.install_recorder()?;
    let _ = HANDLE.set(handle.clone());
    Ok(handle)
}

/// The recorder's handle, once [`install`] ran: for the console's raw
/// metrics.
pub fn handle() -> Option<PrometheusHandle> {
    HANDLE.get().cloned()
}

fn builder() -> Result<PrometheusBuilder, BuildError> {
    PrometheusBuilder::new()
        .set_buckets_for_metric(Matcher::Suffix("_seconds".to_string()), SECONDS)?
        .set_buckets_for_metric(Matcher::Full("clasp_broadcast_fanout".to_string()), FANOUT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latency_and_fanout_histograms_have_buckets() {
        let recorder = builder().unwrap().build_recorder();
        let handle = recorder.handle();
        metrics::with_local_recorder(&recorder, || {
            metrics::histogram!("clasp_ws_handshake_seconds").record(0.003);
            metrics::histogram!("clasp_broadcast_fanout").record(40.0);
        });
        let text = handle.render();
        assert!(
            text.contains("clasp_ws_handshake_seconds_bucket{le=\"0.005\"} 1"),
            "{text}"
        );
        assert!(
            text.contains("clasp_broadcast_fanout_bucket{le=\"50\"} 1"),
            "{text}"
        );
    }
}
