//! Entity registry subcommands: list, get and create entities through the
//! relay's admin API (its `--admin-port`), which takes an admin token.

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Subcommand;
use colored::Colorize;

/// Entity registry API actions
#[derive(Subcommand)]
pub enum EntityApiAction {
    /// List all entities from the relay registry
    List {
        #[command(flatten)]
        api: AdminApi,
    },

    /// Get a single entity by ID
    Get {
        /// Entity ID
        id: String,

        #[command(flatten)]
        api: AdminApi,
    },

    /// Create a new entity in the registry
    Create {
        /// Entity name
        #[arg(long)]
        name: String,

        /// Entity type (device, user, service, router)
        #[arg(long, default_value = "device")]
        r#type: String,

        /// The entity's Ed25519 signing key file (hex), as `clasp identity
        /// generate --out` writes it; its public key is registered
        #[arg(
            long,
            required_unless_present = "public_key",
            conflicts_with = "public_key"
        )]
        key: Option<PathBuf>,

        /// The entity's Ed25519 public key, 64 hex characters
        #[arg(long)]
        public_key: Option<String>,

        #[command(flatten)]
        api: AdminApi,
    },
}

/// Where the relay's admin API is, and the token it takes.
#[derive(clap::Args)]
pub struct AdminApi {
    /// Relay admin API URL (its --admin-port, e.g. http://127.0.0.1:7351)
    #[arg(long, env = "CLASP_RELAY_URL")]
    relay: String,

    /// A token with admin scope
    #[arg(long, env = "CLASP_ADMIN_TOKEN", hide_env_values = true)]
    token: String,
}

impl AdminApi {
    fn url(&self, path: &str) -> String {
        format!("{}{}", self.relay.trim_end_matches('/'), path)
    }

    async fn send(&self, request: reqwest::RequestBuilder, url: &str) -> Result<serde_json::Value> {
        let resp = request
            .bearer_auth(&self.token)
            .send()
            .await
            .with_context(|| format!("Failed to reach relay at {}", url))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            anyhow::bail!("{} returned {}: {}", url, status, body);
        }
        resp.json()
            .await
            .context("Failed to parse the relay's answer as JSON")
    }
}

/// Run an entity subcommand.
pub async fn run(action: EntityApiAction) -> Result<()> {
    match action {
        EntityApiAction::List { api } => handle_list(&api).await,
        EntityApiAction::Get { id, api } => handle_get(&api, &id).await,
        EntityApiAction::Create {
            name,
            r#type,
            key,
            public_key,
            api,
        } => {
            let public_key = match (key, public_key) {
                (Some(path), _) => {
                    crate::hex_encode(crate::load_signing_key(&path)?.verifying_key().as_bytes())
                }
                (None, Some(hex)) => hex,
                (None, None) => anyhow::bail!("--key or --public-key is required"),
            };
            handle_create(&api, &name, &r#type, &public_key).await
        }
    }
}

/// List all entities from the relay's entity registry.
async fn handle_list(api: &AdminApi) -> Result<()> {
    let url = api.url("/api/entities");
    let body = api.send(reqwest::Client::new().get(&url), &url).await?;

    if let Some(entities) = body.as_array() {
        if entities.is_empty() {
            println!("No entities registered.");
            return Ok(());
        }
        println!(
            "{} {} entity(ies):\n",
            "CLASP".cyan().bold(),
            entities.len()
        );
        for entity in entities {
            print_entity(entity);
        }
    } else {
        // Response may be a wrapper object with a field like "entities"
        if let Some(entities) = body.get("entities").and_then(|v| v.as_array()) {
            if entities.is_empty() {
                println!("No entities registered.");
                return Ok(());
            }
            println!(
                "{} {} entity(ies):\n",
                "CLASP".cyan().bold(),
                entities.len()
            );
            for entity in entities {
                print_entity(entity);
            }
        } else {
            // Just print the raw JSON
            println!("{}", serde_json::to_string_pretty(&body)?);
        }
    }

    Ok(())
}

/// Get a single entity by ID from the relay's entity registry.
async fn handle_get(api: &AdminApi, entity_id: &str) -> Result<()> {
    let url = api.url(&format!("/api/entities/{}", entity_id));
    let body = api.send(reqwest::Client::new().get(&url), &url).await?;
    println!("{}", serde_json::to_string_pretty(&body)?);
    Ok(())
}

/// Create a new entity in the relay's entity registry.
async fn handle_create(
    api: &AdminApi,
    name: &str,
    entity_type: &str,
    public_key: &str,
) -> Result<()> {
    let url = api.url("/api/entities");
    let payload = serde_json::json!({
        "name": name,
        "entity_type": entity_type,
        "public_key": public_key,
    });
    let request = reqwest::Client::new().post(&url).json(&payload);
    let body = api.send(request, &url).await?;
    println!("{} Entity created", "OK".green().bold());
    println!("{}", serde_json::to_string_pretty(&body)?);
    Ok(())
}

fn print_entity(entity: &serde_json::Value) {
    let id = entity
        .get("id")
        .or_else(|| entity.get("entity_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("(unknown)");
    let name = entity
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("(unnamed)");
    let etype = entity
        .get("type")
        .or_else(|| entity.get("entity_type"))
        .and_then(|v| v.as_str())
        .unwrap_or("(unknown)");

    println!("  {} {}", id.yellow(), name);
    println!("    Type: {}", etype);

    if let Some(status) = entity.get("status").and_then(|v| v.as_str()) {
        println!("    Status: {}", status);
    }
    println!();
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Serve one HTTP request that answers `[]`, and return the request.
    async fn one_request() -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let served = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut seen = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = socket.read(&mut buf).await.unwrap();
                seen.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&seen).to_string();
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if seen.len() >= end + 4 + length || n == 0 {
                        break;
                    }
                }
            }
            let answer = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n[]";
            socket.write_all(answer.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&seen).to_string()
        });
        (url, served)
    }

    fn api(relay: String) -> AdminApi {
        AdminApi {
            relay,
            token: "admin-token".into(),
        }
    }

    #[tokio::test]
    async fn requests_carry_the_admin_token() {
        let (url, served) = one_request().await;
        handle_list(&api(url)).await.unwrap();
        let request = served.await.unwrap().to_ascii_lowercase();
        assert!(request.starts_with("get /api/entities "), "{request}");
        assert!(
            request.contains("authorization: bearer admin-token"),
            "{request}"
        );
    }

    #[tokio::test]
    async fn create_sends_what_the_relay_reads() {
        let (url, served) = one_request().await;
        handle_create(&api(url), "lamp", "device", "ab12")
            .await
            .unwrap();
        let request = served.await.unwrap();
        let body = &request[request.find("\r\n\r\n").unwrap() + 4..];
        let body: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({"name": "lamp", "entity_type": "device", "public_key": "ab12"})
        );
        assert!(request
            .to_ascii_lowercase()
            .contains("authorization: bearer admin-token"));
    }
}
