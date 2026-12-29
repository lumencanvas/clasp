//! The sweep of MQTT sessions idle past their timeout.

use super::MqttServerAdapter;
use std::sync::Arc;
use std::time::Duration;
use tracing::info;

impl MqttServerAdapter {
    /// Start background cleanup task for timed-out sessions
    pub(super) fn start_cleanup_task(&self) {
        let mqtt_sessions = Arc::clone(&self.mqtt_sessions);
        let clasp_sessions = Arc::clone(&self.sessions);
        let subscriptions = Arc::clone(&self.subscriptions);
        let running = self.running.clone();
        let timeout = Duration::from_secs(self.config.session_timeout_secs);
        let bus = self.bus.clone();

        tokio::spawn(async move {
            let check_interval = Duration::from_secs(30);

            loop {
                tokio::time::sleep(check_interval).await;

                if !running.is_running() {
                    break;
                }

                // Find timed-out sessions
                let timed_out: Vec<String> = mqtt_sessions
                    .iter()
                    .filter(|entry| entry.value().idle_duration() > timeout)
                    .map(|entry| entry.key().clone())
                    .collect();

                for client_id in timed_out {
                    if let Some((_, mqtt_session)) = mqtt_sessions.remove(&client_id) {
                        info!(
                            "MQTT session {} timed out after {:?}",
                            client_id,
                            mqtt_session.idle_duration()
                        );
                        // Clean up CLASP session
                        clasp_sessions.remove(&mqtt_session.clasp_session_id);
                        subscriptions.remove_session(&mqtt_session.clasp_session_id);
                        if let Some(ref bus) = bus {
                            bus.remove_session(&mqtt_session.clasp_session_id).await;
                        }
                    }
                }
            }
        });
    }
}
