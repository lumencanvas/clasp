//! The checks the console runs itself, from what the router and the
//! console know. A host adds its own (see
//! [`HostDiagnostics`](crate::HostDiagnostics)).

use std::time::{Duration, SystemTime};

use crate::diagnostics_host::{folder_checks, Check, CheckState};
use crate::history::Window;
use crate::State;

/// Messages waiting for one client past which it counts as behind.
pub(crate) const BEHIND_QUEUE: usize = 100;

pub(crate) fn own(state: &State) -> Vec<Check> {
    let mut checks = Vec::new();
    room(state, &mut checks);
    behind(state, &mut checks);
    sign_ins(state, &mut checks);
    bus(state, &mut checks);
    federation(state, &mut checks);
    checks.extend(folder_checks(
        "console-data",
        "The console's data folder",
        &state.config.data_dir,
        "--console-data",
    ));
    checks
}

fn room(state: &State, checks: &mut Vec<Check>) {
    let stats = state.router.stats();
    if stats.max_sessions == 0 {
        return;
    }
    let percent = stats.sessions * 100 / stats.max_sessions;
    let state_of = match percent {
        90.. => CheckState::Bad,
        70.. => CheckState::Warn,
        _ => CheckState::Ok,
    };
    let mut check = Check::new(
        "room",
        "Clients",
        "Room for more clients",
        state_of,
        format!(
            "{} of {} client slots are taken ({percent}%).",
            stats.sessions, stats.max_sessions
        ),
    )
    .flag("--max-sessions");
    if state_of != CheckState::Ok {
        check = check.fix("New clients are refused at the limit. Raise --max-sessions if the machine has room, or add a pod.");
    }
    checks.push(check);
}

fn behind(state: &State, checks: &mut Vec<Check>) {
    let dropped: u64 = state
        .history
        .window(Window::Hour)
        .iter()
        .map(|s| s.dropped)
        .sum();
    let waiting = state
        .router
        .sessions()
        .into_iter()
        .filter(|s| !s.internal && s.queued.is_some_and(|q| q.0 >= BEHIND_QUEUE))
        .count();
    let check = if dropped == 0 && waiting == 0 {
        Check::new(
            "behind",
            "Clients",
            "Every client keeps up",
            CheckState::Ok,
            format!("No messages dropped in the last hour, and no client has {BEHIND_QUEUE} or more waiting."),
        )
    } else {
        Check::new(
            "behind",
            "Clients",
            "Every client keeps up",
            CheckState::Warn,
            format!(
                "{dropped} messages dropped in the last hour; {waiting} clients have {BEHIND_QUEUE} or more waiting."
            ),
        )
        .fix("See Who is falling behind: usually a client on a slow link, or one subscribed to more than it reads.")
    };
    checks.push(check);
}

fn sign_ins(state: &State, checks: &mut Vec<Check>) {
    let hour_ago = SystemTime::now() - Duration::from_secs(3600);
    let recent: Vec<_> = state
        .router
        .refused_hellos()
        .into_iter()
        .filter(|h| h.refusal.at >= hour_ago)
        .collect();
    let check = match recent.first() {
        None => Check::new(
            "sign-in",
            "Clients",
            "Clients can sign in",
            CheckState::Ok,
            "No client was refused at sign-in in the last hour.",
        ),
        Some(newest) => {
            let from = newest
                .peer
                .and_then(|p| p.addr)
                .map(|a| format!(" from {}", a.ip()))
                .unwrap_or_default();
            let name = if newest.name.is_empty() {
                "a client".to_string()
            } else {
                newest.name.clone()
            };
            Check::new(
                "sign-in",
                "Clients",
                "Clients can sign in",
                CheckState::Warn,
                format!(
                    "{} refused at sign-in in the last hour. The newest, {name}{from}, was told: {}",
                    plural(recent.len(), "client was", "clients were"),
                    crate::redact::redact(&newest.refusal.message)
                ),
            )
            .fix("Look at the client's token on the Access page. The list of refused sign-ins below has each one.")
        }
    };
    checks.push(check);
}

fn bus(state: &State, checks: &mut Vec<Check>) {
    let Some(bus) = state.router.cluster().bus else {
        checks.push(
            Check::new(
                "bus",
                "Cluster",
                "Cluster bus",
                CheckState::Off,
                "This relay runs on its own.",
            )
            .flag("--nats-url"),
        );
        return;
    };
    let silent: Vec<_> = bus
        .pods
        .iter()
        .filter(|p| !p.alive)
        .map(|p| p.pod_id.as_str())
        .collect();
    let check = if !bus.connected {
        Check::new("bus", "Cluster", "Cluster bus", CheckState::Bad, "The relay cannot reach the bus, so signals do not cross to the other pods.")
            .fix("Check that the NATS server is up and --nats-url points at it. The relay reconnects by itself.")
    } else if !silent.is_empty() {
        Check::new(
            "bus",
            "Cluster",
            "Cluster bus",
            CheckState::Warn,
            format!("Connected, but not hearing {}: {}.", plural(silent.len(), "pod", "pods"), silent.join(", ")),
        )
        .fix("A pod that stopped is forgotten after a while. One that is running but silent cannot reach the bus: look at its log.")
    } else if bus.dropped_publishes > 0 {
        Check::new(
            "bus",
            "Cluster",
            "Cluster bus",
            CheckState::Warn,
            format!("Connected. {} signals were dropped instead of published while the bus was slow or away.", bus.dropped_publishes),
        )
    } else {
        Check::new(
            "bus",
            "Cluster",
            "Cluster bus",
            CheckState::Ok,
            format!("Connected, hearing {}.", plural(bus.pods.len(), "other pod", "other pods")),
        )
    }
    .flag("--nats-url");
    checks.push(check);
}

fn federation(state: &State, checks: &mut Vec<Check>) {
    let Some(host) = state.federation.read().unwrap().clone() else {
        return;
    };
    let link = host.leaf();
    let (state_of, detail) = match link.state.as_str() {
        "connected" => (CheckState::Ok, format!("Connected to {}.", link.hub)),
        "connecting" => (CheckState::Warn, format!("Connecting to {}.", link.hub)),
        _ => (
            CheckState::Bad,
            format!(
                "Not connected to {}{}",
                link.hub,
                link.problem
                    .as_deref()
                    .map(|p| format!(": {}", crate::redact::redact(p)))
                    .unwrap_or_else(|| ".".into())
            ),
        ),
    };
    let mut check = Check::new(
        "federation",
        "Federation",
        "Link to the hub",
        state_of,
        detail,
    )
    .flag("--federation-hub");
    if state_of == CheckState::Bad {
        check = check.fix("Check that the hub is up and that its token for this site (--federation-token) is still good. The link tries again by itself.");
    }
    checks.push(check);
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}
