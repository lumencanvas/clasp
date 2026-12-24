//! What the operator's files add to the write path: the rules engine,
//! LensVM transforms, and the write validator and snapshot filter (from the
//! library API or the app config).

use std::sync::Arc;

#[cfg(any(feature = "rules", feature = "lens"))]
use anyhow::{Context, Result};
use clasp_router::{Router, SnapshotFilter, WriteValidator};

use crate::config::RelayConfig;

/// Rules with an interval trigger: their id and period in seconds.
#[cfg(feature = "rules")]
pub(super) type IntervalRules = Vec<(String, u64)>;

/// Load the rules file `config` names, if any, into a rules engine on
/// `router`. Returns the rules that run on a timer, for
/// [`spawn_interval_rules`](super::tasks::spawn_interval_rules).
#[cfg(feature = "rules")]
pub(super) fn attach_rules(
    router: Router,
    config: &RelayConfig,
) -> Result<(Router, IntervalRules)> {
    let mut interval_rules = IntervalRules::new();
    let Some(ref rules_path) = config.rules else {
        return Ok((router, interval_rules));
    };
    let json = std::fs::read_to_string(rules_path)
        .with_context(|| format!("Failed to read rules file {}", rules_path.display()))?;
    let (rules, warnings) = clasp_rules::parse_rules_file_replacing(&json)
        .with_context(|| format!("Failed to parse rules JSON from {}", rules_path.display()))?;
    for warning in warnings {
        tracing::warn!("{}: {}", rules_path.display(), warning);
    }
    let mut engine = clasp_rules::RulesEngine::new();
    for rule in &rules {
        if let clasp_rules::Trigger::OnInterval { seconds } = &rule.trigger {
            interval_rules.push((rule.id.clone(), *seconds));
        }
        engine
            .add_rule(rule.clone())
            .with_context(|| format!("Failed to add rule '{}'", rule.id))?;
    }
    tracing::info!(
        "Rules engine: {} rule(s) from {}",
        rules.len(),
        rules_path.display()
    );
    if !interval_rules.is_empty() {
        tracing::info!(
            "Rules: {} interval trigger(s) registered",
            interval_rules.len()
        );
    }
    Ok((router.with_rules(engine), interval_rules))
}

/// Load the LensVM transforms `config` names, if any, onto `router`.
#[cfg(feature = "lens")]
pub(super) fn attach_lenses(router: Router, config: &RelayConfig) -> Result<Router> {
    let Some(ref lenses_path) = config.lenses else {
        return Ok(router);
    };
    let json = std::fs::read_to_string(lenses_path)
        .with_context(|| format!("Failed to read lenses file {}", lenses_path.display()))?;
    let lens_configs: Vec<crate::lens::LensConfigEntry> = serde_json::from_str(&json)
        .with_context(|| format!("Failed to parse lenses JSON from {}", lenses_path.display()))?;
    let transform = Arc::new(crate::lens::LensTransformPipeline::from_configs(
        &lens_configs,
    )?);
    tracing::info!(
        "LensVM: {} transform(s) from {}",
        lens_configs.len(),
        lenses_path.display()
    );
    Ok(router.with_transforms(transform))
}

/// Set the write validator and snapshot filter. One given through the
/// library API (`write_validator`, `snapshot_filter`) takes precedence over
/// the app config's rules.
pub(super) fn attach_validators(
    router: &mut Router,
    config: &RelayConfig,
    write_validator: Option<Arc<dyn WriteValidator>>,
    snapshot_filter: Option<Arc<dyn SnapshotFilter>>,
) {
    if let Some(validator) = write_validator {
        router.set_write_validator_arc(validator);
        tracing::info!("Custom write validator enabled (library override)");
    } else if let Some(ref ac) = config.app_config {
        if !ac.write_rules.is_empty() {
            let v = Arc::new(crate::app_config::RuleWriteValidator::new(
                ac.write_rules.clone(),
            ));
            router.set_write_validator_arc(v);
            tracing::info!(
                "Rule-based write validator: {} rule(s) from app config",
                ac.write_rules.len()
            );
        }
    }
    if let Some(filter) = snapshot_filter {
        router.set_snapshot_filter_arc(filter);
        tracing::info!("Custom snapshot filter enabled (library override)");
    } else if let Some(ref ac) = config.app_config {
        if !ac.snapshot_transforms.is_empty() || !ac.snapshot_visibility.is_empty() {
            let f = Arc::new(crate::app_config::RuleSnapshotFilter::new(
                ac.snapshot_transforms.clone(),
                ac.snapshot_visibility.clone(),
            ));
            router.set_snapshot_filter_arc(f);
            tracing::info!(
                "Rule-based snapshot filter: {} transform(s), {} visibility rule(s) from app config",
                ac.snapshot_transforms.len(),
                ac.snapshot_visibility.len()
            );
        }
    }
}
