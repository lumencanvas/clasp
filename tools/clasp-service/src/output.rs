//! The service's stdout: one JSON message per line.
//!
//! Replies and signals are written from different tasks. The app parses
//! stdout line by line, so a message and its newline go out as one write
//! under a lock; two messages can never share a line.

use std::sync::Arc;

use serde::Serialize;
use tokio::io::{AsyncWriteExt, Stdout};
use tokio::sync::Mutex;

#[derive(Clone)]
pub struct Lines(Arc<Mutex<Stdout>>);

impl Lines {
    pub fn stdout() -> Self {
        Self(Arc::new(Mutex::new(tokio::io::stdout())))
    }

    pub async fn write(&self, message: &impl Serialize) {
        let Ok(mut line) = serde_json::to_vec(message) else {
            return;
        };
        line.push(b'\n');
        let mut out = self.0.lock().await;
        let _ = out.write_all(&line).await;
        let _ = out.flush().await;
    }
}
