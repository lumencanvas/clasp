# clasp-rules

Server-side reactive automation engine for CLASP routers.

Which crate do you need? See the [table in the Rust SDK guide](https://docs.clasp.to/sdk/rust#which-crate-do-i-need).

## Features

- **Reactive Triggers**: fire on state change, a value past a threshold, events, or intervals
- **Conditional Execution**: guard rules with comparisons against live state
- **Transforms**: scale, clamp, invert, or threshold the trigger's value
- **Loop Prevention**: origin tagging keeps a rule's actions from triggering rules
- **Cooldowns**: per-rule minimum time between firings
- **JSON Rules**: load rules from a JSON file (`parse_rules_file`)

## Installation

```toml
[dependencies]
clasp-rules = "5.0"
```

## Usage

### Motion Sensor to Lights (OnChange)

```rust
use clasp_rules::{Rule, Trigger, RuleAction, RulesEngine};
use clasp_core::Value;
use std::time::Duration;

let rule = Rule {
    id: "motion-lights".to_string(),
    name: "Motion activates lights".to_string(),
    enabled: true,
    trigger: Trigger::OnChange {
        pattern: "/sensors/*/motion".to_string(),
    },
    conditions: vec![],
    actions: vec![RuleAction::Set {
        address: "/lights/hallway/brightness".to_string(),
        value: Value::Float(1.0),
    }],
    cooldown: Some(Duration::from_secs(5)),
};

let mut engine = RulesEngine::new();
engine.add_rule(rule)?;
```

### Threshold Alert

```rust
use clasp_rules::{Trigger, Condition, CompareOp, RuleAction};
use clasp_core::{Value, SignalType};

let rule = Rule {
    id: "temp-alert".to_string(),
    name: "High temperature alert".to_string(),
    enabled: true,
    trigger: Trigger::OnThreshold {
        address: "/sensors/room1/temperature".to_string(),
        above: Some(30.0),
        below: None,
    },
    conditions: vec![Condition {
        address: "/system/alerts/enabled".to_string(),
        op: CompareOp::Eq,
        value: Value::Bool(true),
    }],
    actions: vec![RuleAction::Publish {
        address: "/alerts/temperature".to_string(),
        signal: SignalType::Event,
        value: Some(Value::String("High temperature in room 1".into())),
    }],
    cooldown: Some(Duration::from_secs(60)),
};
```

### SetFromTrigger with Scale Transform

```rust
use clasp_rules::{RuleAction, Transform};

// Map a 0-1 slider to 0-255 DMX range
let rule = Rule {
    id: "slider-to-dmx".to_string(),
    name: "Scale slider to DMX".to_string(),
    enabled: true,
    trigger: Trigger::OnChange {
        pattern: "/controls/slider1".to_string(),
    },
    conditions: vec![],
    actions: vec![RuleAction::SetFromTrigger {
        address: "/dmx/1/channel/1".to_string(),
        transform: Transform::Scale {
            scale: 255.0,
            offset: 0.0,
        },
    }],
    cooldown: None,
};
```

### Periodic Heartbeat (OnInterval)

```rust
let rule = Rule {
    id: "heartbeat".to_string(),
    name: "Periodic heartbeat".to_string(),
    enabled: true,
    trigger: Trigger::OnInterval { seconds: 10 },
    conditions: vec![],
    actions: vec![RuleAction::Publish {
        address: "/system/heartbeat".to_string(),
        signal: SignalType::Event,
        value: None,
    }],
    cooldown: None,
};
```

### Evaluate Rules

```rust
let actions = engine.evaluate(
    "/sensors/room1/motion",    // address that changed
    &Value::Bool(true),         // new value
    SignalType::Param,          // signal type
    None,                       // origin (None = from client)
    |addr| {                    // state lookup function
        // Return current value for an address
        Some(Value::Bool(true))
    },
);

for action in actions {
    println!("Rule {} fires: {:?}", action.rule_id, action.action);
    // Execute action.action against the router
}

// For interval rules
let intervals = engine.interval_rules(); // Vec<(rule_id, seconds)>
let actions = engine.evaluate_interval("heartbeat", |addr| None);
```

### JSON Rule Definition

A rules file, as `parse_rules_file` and the relay's `--rules` read it, is an
object with a `rules` array. Triggers, actions and transforms are tagged by
`type` in snake case, `name` defaults to the id, `enabled` to true, and
`cooldown` is in seconds:

```json
{
  "rules": [
    {
      "id": "motion-lights",
      "trigger": { "type": "on_change", "pattern": "/sensors/*/motion" },
      "actions": [
        { "type": "set", "address": "/lights/hallway/brightness", "value": 1.0 }
      ],
      "cooldown": 5
    }
  ]
}
```

```rust
let rules = clasp_rules::parse_rules_file(&std::fs::read_to_string("rules.json")?)?;
for rule in rules {
    engine.add_rule(rule)?;
}
```

In this format the scale transform's field is `factor`:
`{ "type": "scale", "factor": 255.0, "offset": 0.0 }`. The full format is in the
[rules schema](https://github.com/lumencanvas/clasp/blob/main/docs/reference/rules-schema.md).

A bare array of rules is read too, and so is a rule in the form `Rule`
serializes to (externally tagged, with `name` and `enabled` required):

```json
{
  "id": "motion-lights",
  "name": "Motion activates lights",
  "enabled": true,
  "trigger": {
    "OnChange": {
      "pattern": "/sensors/*/motion"
    }
  },
  "conditions": [],
  "actions": [
    {
      "Set": {
        "address": "/lights/hallway/brightness",
        "value": 1.0
      }
    }
  ],
  "cooldown": {
    "secs": 5,
    "nanos": 0
  }
}
```

Rule ids must be unique: `parse_rules_file` refuses a file that repeats one.
`parse_rules_file_replacing` reads such a file as the 4.5 relay did, keeping the
later rule, and returns a warning for each replacement; the relay's `--rules`
uses it and logs each warning.

## Configuration Reference

### Rule

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `id` | `String` | required | Unique rule identifier |
| `name` | `String` | required | Human-readable name |
| `enabled` | `bool` | required | Whether the rule is active |
| `trigger` | `Trigger` | required | What triggers the rule |
| `conditions` | `Vec<Condition>` | `[]` | Additional conditions (all must be true) |
| `actions` | `Vec<RuleAction>` | required | Actions to execute when the rule fires |
| `cooldown` | `Option<Duration>` | `None` | Minimum time between firings |

### Trigger Variants

| Variant | Fields | Description |
|---------|--------|-------------|
| `OnChange` | `pattern: String` | Fires when a param matching the pattern changes |
| `OnThreshold` | `address: String`, `above: Option<f64>`, `below: Option<f64>` | Fires on each write of a number above `above` or below `below` to the address, not only when it crosses |
| `OnEvent` | `pattern: String` | Fires when an event matching the pattern is published |
| `OnInterval` | `seconds: u64` | Fires periodically |

### Condition

| Field | Type | Description |
|-------|------|-------------|
| `address` | `String` | CLASP address to check |
| `op` | `CompareOp` | `Eq`, `Ne`, `Gt`, `Gte`, `Lt`, `Lte` |
| `value` | `Value` | Value to compare against |

### RuleAction Variants

| Variant | Fields | Description |
|---------|--------|-------------|
| `Set` | `address`, `value` | Set a parameter to a fixed value |
| `Publish` | `address`, `signal`, `value?` | Publish a signal of type `signal` (an event in the examples) |
| `SetFromTrigger` | `address`, `transform` | Copy trigger's value with optional transform |
| `Delay` | `milliseconds` | Accepted, but does nothing yet: the router skips it and runs the next action at once |

### Transform Variants

| Variant | Fields | Description |
|---------|--------|-------------|
| `Identity` | none | Pass through unchanged |
| `Scale` | `scale`, `offset` | `output = input * scale + offset` |
| `Clamp` | `min`, `max` | Clamp to range `[min, max]` |
| `Threshold` | `value` | `true` if input > value, else `false` |
| `Invert` | `min`, `max` | `output = max - (input - min)` |

## Loop Prevention

Actions produced by rules carry an `origin` field (`"rule:{id}"` or `"interval:{id}"`). The engine skips evaluation when the origin starts with `"rule:"`, preventing infinite feedback loops.

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.

---

Maintained by [LumenCanvas](https://lumencanvas.studio)
