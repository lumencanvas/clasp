//! The router's sharded param store keeps to its limits, and a flood of
//! writes to one namespace evicts that namespace's params, not others'.

use clasp_core::state::StateStoreConfig;
use clasp_core::Value;
use clasp_router::{RouterState, RouterStateConfig};

fn state(max_params: Option<usize>, max_bytes: Option<usize>) -> RouterState {
    RouterState::with_config(RouterStateConfig {
        param_config: StateStoreConfig {
            max_params,
            max_bytes,
            ..StateStoreConfig::unlimited()
        },
        ..RouterStateConfig::unlimited()
    })
}

fn put(state: &RouterState, address: &str, bytes: usize) {
    let _ = state.set(
        address,
        Value::String("v".repeat(bytes)),
        &"writer".to_string(),
        None,
        false,
        false,
        None,
    );
}

#[test]
fn a_flood_in_one_namespace_leaves_the_others() {
    let state = state(Some(1600), None);
    for i in 0..20 {
        put(&state, &format!("/chat/{i}"), 20);
    }
    for i in 0..20_000 {
        put(&state, &format!("/flood/{i}"), 20);
    }
    assert!(state.len() <= 1600, "{} params held", state.len());
    for i in 0..20 {
        assert!(
            state.get(&format!("/chat/{i}")).is_some(),
            "/chat/{i} evicted"
        );
    }
}

#[test]
fn large_values_are_held_to_the_byte_limit() {
    let max = 4 * 1024 * 1024;
    let state = state(None, Some(max));
    for i in 0..20 {
        put(&state, &format!("/chat/{i}"), 20);
    }
    for i in 0..2_000 {
        put(&state, &format!("/flood/{i}"), 16 * 1024);
    }
    let held: usize = state
        .get_matching("/flood/**")
        .iter()
        .map(|(_, param)| param.value.approx_bytes())
        .sum();
    assert!(held <= max, "{held} bytes held");
    for i in 0..20 {
        assert!(
            state.get(&format!("/chat/{i}")).is_some(),
            "/chat/{i} evicted"
        );
    }
}
