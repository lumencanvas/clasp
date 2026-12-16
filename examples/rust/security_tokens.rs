//! CLASP Security & Capability Tokens Example (Rust)
//!
//! Demonstrates authentication and authorization with CPSK tokens.
//!
//! Usage:
//!   # A token file: one token per line, then its scopes
//!   cat > tokens.txt <<'TOKENS'
//!   cpsk_read_only_demo_token read:/**
//!   cpsk_lights_control_demo_token read:/**,write:/lights/**
//!   cpsk_admin_demo_token admin:/**
//!   TOKENS
//!
//!   # Start a router that requires a token
//!   cargo run -p clasp-router-server -- --listen 127.0.0.1:7330 \
//!     --auth-mode authenticated --token-file tokens.txt
//!
//!   # Run the example
//!   cargo run -p clasp-examples --example security_tokens

use clasp_client::{Clasp, ClientError};
use std::env;
use std::time::Duration;

/// Write, then report whether the router refused it. A write does not wait
/// for an answer: a refusal arrives as ERROR 301, kept as the last error.
async fn try_write(client: &Clasp, address: &str, value: f64) -> anyhow::Result<()> {
    client.clear_error();
    client.set(address, value).await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    match client.last_error() {
        Some(e) => println!("Writing {address}: refused, {} {}", e.code, e.message),
        None => println!("Set {address} = {value} (allowed)"),
    }
    Ok(())
}

async fn connect(url: &str, name: &str, token: &str) -> Result<Clasp, ClientError> {
    Clasp::builder(url).name(name).token(token).connect().await
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    println!("=== CLASP Security & Tokens Example (Rust) ===");

    let url = env::var("CLASP_URL").unwrap_or_else(|_| "ws://localhost:7330".to_string());
    println!("Server: {}", url);

    let read_token =
        env::var("READ_TOKEN").unwrap_or_else(|_| "cpsk_read_only_demo_token".to_string());
    let lights_token =
        env::var("LIGHTS_TOKEN").unwrap_or_else(|_| "cpsk_lights_control_demo_token".to_string());
    let admin_token =
        env::var("ADMIN_TOKEN").unwrap_or_else(|_| "cpsk_admin_demo_token".to_string());

    // Does the router require a token?
    match Clasp::builder(&url).name("Probe").connect().await {
        Ok(client) => {
            println!("\nThe router is in open mode (no token needed); start it with --auth-mode authenticated");
            client.close().await;
            return Ok(());
        }
        Err(ClientError::TokenRefused { code, message }) => {
            println!("\nThe router requires a token ({code}: {message}): running the demos");
        }
        Err(e) => return Err(e.into()),
    }

    // =====================
    // Read-Only Demo
    // =====================
    println!("\n=== Read-Only Token Demo ===");
    println!("Scope: read:/**");

    let client = connect(&url, "Read-Only Client", &read_token).await?;
    println!("Connected with read-only token");

    client
        .subscribe("/lights/**", |value, address| {
            println!("[READ] {} = {:?}", address, value);
        })
        .await?;
    println!("Subscribed to /lights/** (allowed)");

    try_write(&client, "/lights/1/brightness", 0.5).await?;
    client.close().await;

    // =====================
    // Scoped Write Demo
    // =====================
    println!("\n=== Scoped Write Token Demo ===");
    println!("Scope: read:/**,write:/lights/**");

    let client = connect(&url, "Lights Controller", &lights_token).await?;
    println!("Connected with lights control token");

    try_write(&client, "/lights/living-room/brightness", 0.75).await?;
    try_write(&client, "/audio/master/volume", 0.8).await?;
    client.close().await;

    // =====================
    // Admin Demo
    // =====================
    println!("\n=== Admin Token Demo ===");
    println!("Scope: admin:/**");

    let client = connect(&url, "Admin Client", &admin_token).await?;
    println!("Connected with admin token");

    try_write(&client, "/lights/1/brightness", 1.0).await?;
    try_write(&client, "/audio/master/volume", 0.7).await?;
    client.close().await;

    // =====================
    // Bad Token Demo
    // =====================
    println!("\n=== Bad Token Demo ===");
    match connect(&url, "Bad Client", "cpsk_not_a_real_token").await {
        Err(ClientError::TokenRefused { code, message }) => {
            println!("Connection refused as expected: {code} {message}")
        }
        Err(e) => println!("Connection failed: {e}"),
        Ok(client) => {
            println!("Connected with a bad token: UNEXPECTED");
            client.close().await;
        }
    }

    println!("\n=== All security demos complete ===");
    Ok(())
}
