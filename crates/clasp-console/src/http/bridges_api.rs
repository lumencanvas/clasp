//! Bridges: everyone signed in sees them and how they are doing; an
//! operator restarts one; an admin adds, changes and removes them, since a
//! bridge opens ports and devices on the host. Every change is audited,
//! with secret options left out.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use clasp_bridge_host::{Devices, HostedBridge, ProtocolInfo};
use serde::{Deserialize, Serialize};

use super::guard::Caller;
use super::{blocking, ApiError, ApiResult, Shared};
use crate::actions::Action;
use crate::bridges_host::{BridgeCheck, BridgeView, HostBridges};

#[derive(Serialize)]
pub(crate) struct BridgesBody {
    /// The host runs bridges.
    hosting: bool,
    file: Option<String>,
    protocols: Vec<ProtocolInfo>,
    bridges: Vec<BridgeView>,
    /// Addresses of this machine, for the addresses a bridge listens on.
    addresses: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct BridgeBody {
    bridge: HostedBridge,
}

#[derive(Serialize)]
pub(crate) struct Done {
    ok: bool,
}

fn host(state: &Shared) -> Result<Arc<dyn HostBridges>, ApiError> {
    state.bridges.read().unwrap().clone().ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "This relay does not run bridges: it was built without the bridges feature.",
        )
    })
}

fn audit(state: &Shared, caller: &Caller, action: &str, id: &str, detail: Option<String>) {
    state.accounts.audit.record(
        &caller.user.name,
        action,
        &format!("bridge {id}"),
        detail,
        Some(caller.ip.to_string()),
    );
}

pub(crate) async fn list(State(state): State<Shared>, _: Caller) -> ApiResult<BridgesBody> {
    let addresses = crate::reach::reach().addresses;
    let Some(host) = state.bridges.read().unwrap().clone() else {
        return Ok(Json(BridgesBody {
            hosting: false,
            file: None,
            protocols: Vec::new(),
            bridges: Vec::new(),
            addresses,
        }));
    };
    let (file, protocols, bridges) =
        blocking(move || (host.file(), host.protocols(), host.list())).await?;
    Ok(Json(BridgesBody {
        hosting: true,
        file,
        protocols,
        bridges,
        addresses,
    }))
}

pub(crate) async fn devices(State(state): State<Shared>, caller: Caller) -> ApiResult<Devices> {
    caller.may(Action::Configure)?;
    let host = host(&state)?;
    Ok(Json(blocking(move || host.devices()).await?))
}

pub(crate) async fn check(
    State(state): State<Shared>,
    caller: Caller,
    Json(body): Json<BridgeBody>,
) -> ApiResult<BridgeCheck> {
    caller.may(Action::Configure)?;
    let host = host(&state)?;
    blocking(move || host.check(&body.bridge))
        .await?
        .map(Json)
        .map_err(ApiError::bad)
}

#[derive(Deserialize)]
pub(crate) struct BrowseBody {
    bridge: HostedBridge,
    /// Where to look, as a source; the device's top when left out.
    at: Option<String>,
}

/// Look through the device a bridge (saved or still being made) connects
/// to, for points to pick. The relay connects out to the device, so only
/// those who may change bridges may ask.
pub(crate) async fn browse(
    State(state): State<Shared>,
    caller: Caller,
    Json(body): Json<BrowseBody>,
) -> ApiResult<serde_json::Value> {
    caller.may(Action::Configure)?;
    let host = host(&state)?;
    host.browse(&body.bridge, body.at)
        .await
        .map(Json)
        .map_err(ApiError::bad)
}

pub(crate) async fn save(
    State(state): State<Shared>,
    caller: Caller,
    Path(id): Path<String>,
    Json(body): Json<BridgeBody>,
) -> ApiResult<Done> {
    caller.may(Action::Configure)?;
    if body.bridge.id != id {
        return Err(ApiError::bad("The bridge's id does not match the address."));
    }
    let host = host(&state)?;
    let replacing = host.list().iter().any(|b| b.settings.id == id);
    let shown = body.bridge.redacted();
    blocking(move || host.save(body.bridge))
        .await?
        .map_err(ApiError::bad)?;
    let detail = serde_json::to_string(&shown).unwrap_or_default();
    audit(
        &state,
        &caller,
        if replacing {
            "change-bridge"
        } else {
            "add-bridge"
        },
        &id,
        Some(detail.chars().take(400).collect()),
    );
    Ok(Json(Done { ok: true }))
}

pub(crate) async fn remove(
    State(state): State<Shared>,
    caller: Caller,
    Path(id): Path<String>,
) -> ApiResult<Done> {
    caller.may(Action::Configure)?;
    let host = host(&state)?;
    let key = id.clone();
    let removed = blocking(move || host.remove(&key))
        .await?
        .map_err(ApiError::bad)?;
    if !removed {
        return Err(ApiError::not_found("bridge"));
    }
    audit(&state, &caller, "remove-bridge", &id, None);
    Ok(Json(Done { ok: true }))
}

pub(crate) async fn restart(
    State(state): State<Shared>,
    caller: Caller,
    Path(id): Path<String>,
) -> ApiResult<Done> {
    caller.may(Action::RestartBridges)?;
    let host = host(&state)?;
    let key = id.clone();
    if !blocking(move || host.restart(&key)).await? {
        return Err(ApiError::bad("That bridge is not running."));
    }
    audit(&state, &caller, "restart-bridge", &id, None);
    Ok(Json(Done { ok: true }))
}
