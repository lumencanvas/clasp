//! `clasp pub` and `clasp sub`: write one value to a router, or print what a
//! pattern receives.

use anyhow::{bail, Context, Result};
use clasp_client::Clasp;
use clasp_core::Value;
use std::time::Duration;

/// How long `clasp pub` waits for the router to refuse the write before it
/// reports success. The router answers a refusal with an ERROR right away.
const REFUSAL_WAIT: Duration = Duration::from_millis(300);

/// A value given on the command line: JSON if it parses as JSON, otherwise
/// the text as a string.
pub fn parse_value(text: &str) -> Value {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|json| serde_json::from_value(json).ok())
        .unwrap_or_else(|| Value::String(text.to_string()))
}

/// One line of `clasp sub` output: the address, a space, the value as JSON.
pub fn format_update(address: &str, value: &Value) -> String {
    let json = serde_json::to_string(value).unwrap_or_else(|_| format!("{:?}", value));
    format!("{} {}", address, json)
}

/// Connect to `router`, presenting `token` if given.
pub async fn connect(router: &str, name: &str, token: Option<&str>) -> Result<Clasp> {
    let mut builder = Clasp::builder(router).name(name);
    if let Some(token) = token {
        builder = builder.token(token);
    }
    builder
        .connect()
        .await
        .with_context(|| format!("connecting to {}", router))
}

/// Send `value` to `address` as a SET, or as an event when `event` is set,
/// and fail if the router refuses it.
pub async fn publish(client: &Clasp, address: &str, value: Value, event: bool) -> Result<()> {
    if event {
        client.emit(address, value).await?;
    } else {
        client.set(address, value).await?;
    }
    tokio::time::sleep(REFUSAL_WAIT).await;
    if let Some(error) = client.last_error() {
        bail!("the router refused it: {} {}", error.code, error.message);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clasp_test_utils::TestRouter;
    use std::sync::{Arc, Mutex};

    #[test]
    fn values_are_json_or_text() {
        assert_eq!(parse_value("0.5"), Value::Float(0.5));
        assert_eq!(parse_value("3"), Value::Int(3));
        assert_eq!(parse_value("true"), Value::Bool(true));
        assert_eq!(parse_value("\"x\""), Value::String("x".into()));
        assert_eq!(parse_value("hello"), Value::String("hello".into()));
        assert!(matches!(parse_value("[1,2]"), Value::Array(ref a) if a.len() == 2));
        assert!(matches!(parse_value("{\"a\":1}"), Value::Map(_)));
    }

    #[test]
    fn an_update_prints_as_address_and_json() {
        assert_eq!(format_update("/a/b", &Value::Float(0.5)), "/a/b 0.5");
        assert_eq!(format_update("/a", &Value::String("x".into())), "/a \"x\"");
    }

    /// `clasp pub` reaches a subscriber, as a SET and as an event.
    #[tokio::test]
    async fn published_values_reach_a_subscriber() {
        let router = TestRouter::start().await;
        let url = router.url();
        let sub = connect(&url, "sub", None).await.unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = Arc::clone(&seen);
        sub.subscribe("/cli/**", move |v, a| {
            s2.lock().unwrap().push(format_update(a, &v));
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;

        let publisher = connect(&url, "pub", None).await.unwrap();
        publish(&publisher, "/cli/level", parse_value("0.5"), false)
            .await
            .unwrap();
        publish(&publisher, "/cli/go", parse_value("hi"), true)
            .await
            .unwrap();
        publisher.close().await;
        tokio::time::sleep(Duration::from_millis(200)).await;

        let seen = seen.lock().unwrap().clone();
        assert!(seen.contains(&"/cli/level 0.5".to_string()), "{seen:?}");
        assert!(seen.contains(&"/cli/go \"hi\"".to_string()), "{seen:?}");
    }
}
