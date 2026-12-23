---
title: Rules Engine
description: Server-side reactive automation with triggers, conditions, and actions
order: 2
---

# Rules Engine

The rules engine lets you define server-side automation: when a value changes or crosses a threshold, automatically set other values, emit events, or transform data. Rules run on the relay, for writes from CLASP, MQTT and OSC clients alike, and respond faster than a round-trip to an external service.

## Enable

The rules engine requires the `rules` feature flag at build time and a rules file at runtime:

```bash
clasp-relay --rules ./rules.json
```

If you build with `--features full`, rules support is included.

## Rule Structure

A rules file contains a JSON object with a `rules` array. Each rule has the following fields:

```json
{
  "rules": [
    {
      "id": "unique-rule-id",
      "name": "Human-readable name",
      "enabled": true,
      "trigger": {},
      "conditions": [],
      "actions": [],
      "cooldown": 0
    }
  ]
}
```

| Field | Required | Description |
|-------|----------|-------------|
| `id` | Yes | Unique identifier for the rule |
| `name` | No | Human-readable label |
| `enabled` | No | Whether the rule is active (default `true`) |
| `trigger` | Yes | What causes the rule to evaluate |
| `conditions` | No | Additional state checks that must pass |
| `actions` | Yes | What happens when the rule fires |
| `cooldown` | No | Minimum seconds between firings (default: none) |

## Triggers

Each rule has exactly one trigger. The trigger determines when the rule is evaluated.

### on_change

Fires when any param matching the pattern is set.

```json
{
  "type": "on_change",
  "pattern": "/sensors/**"
}
```

Wildcards `*` (single segment) and `**` (multi-segment) are supported. This trigger fires on every write to any path under `/sensors/`.

### on_threshold

Fires when a specific param is set to a number past the threshold. It fires on every such write, not once on the crossing: a sensor that keeps reporting values above 30 fires the rule each time, so pair it with a `cooldown`.

```json
{
  "type": "on_threshold",
  "address": "/sensors/temp",
  "above": 30.0
}
```

Use `above` to fire for values greater than the threshold, or `below` for values less than it:

```json
{
  "type": "on_threshold",
  "address": "/sensors/humidity",
  "below": 20.0
}
```

### on_event

Fires when an event matching the pattern is published.

```json
{
  "type": "on_event",
  "pattern": "/alerts/**"
}
```

Unlike `on_change`, this trigger responds to events (fire-and-forget signals) rather than param state changes.

### on_interval

Fires periodically on a timer.

```json
{
  "type": "on_interval",
  "seconds": 60
}
```

It fires once when the relay starts and then every `seconds` (at least 1). Useful for periodic state checks, heartbeat signals, or cleanup tasks.

In a [cluster](../deployment/cluster.md#what-crosses-pods), every relay runs its own timer and applies the actions locally, so they do not reach other relays.

## Conditions

Conditions are an optional array of state checks. All conditions must be true for the rule to fire. If any condition fails, the trigger is consumed but no actions execute.

```json
{
  "conditions": [
    {"address": "/system/alerts-enabled", "op": "eq", "value": true},
    {"address": "/system/mode", "op": "ne", "value": "maintenance"}
  ]
}
```

Each condition reads the current state at `address` and compares it to `value` using the operator `op`.

| Operator | Description |
|----------|-------------|
| `eq` | Equal |
| `ne` | Not equal |
| `gt` | Greater than |
| `gte` | Greater than or equal |
| `lt` | Less than |
| `lte` | Less than or equal |

Conditions are evaluated at the moment the trigger fires. If no value is stored at the condition's address, the condition fails. Both sides must have the same type: an integer `1` does not equal a float `1.0`, and `gt`, `gte`, `lt` and `lte` are false for anything but two numbers.

## Actions

Actions execute in order when a rule fires. A rule must have at least one action.

### set

Sets a param to a fixed value.

```json
{
  "type": "set",
  "address": "/hvac/fan",
  "value": true
}
```

### publish

Emits an event. The event is delivered to the matching subscribers and is not stored: it does not go into the event log even on a `--replay-pattern` address. In a [cluster](../deployment/cluster.md#what-crosses-pods), the events and SETs of a rule that a write triggered reach every relay; those of an `on_interval` rule stay on the relay whose timer fired.

```json
{
  "type": "publish",
  "address": "/alerts/high-temp",
  "value": {"source": "temp-alert", "threshold": 30.0}
}
```

### set_from_trigger

Copies the trigger's value to another address, optionally applying a transform, so you can derive values from incoming data. For an `on_event` trigger the value is the event's value; an `on_interval` trigger has none, so the target is set to null.

```json
{
  "type": "set_from_trigger",
  "address": "/display/temp-f",
  "transform": {
    "type": "scale",
    "factor": 1.8,
    "offset": 32
  }
}
```

If the trigger value is `25.0` (Celsius), this writes `77.0` (Fahrenheit) to `/display/temp-f`.

When no transform is specified, the trigger value is copied as-is (identity transform).

### delay

Parsed, but not carried out: the relay runs every action of a rule at once, so a delay pauses nothing.

```json
{
  "type": "delay",
  "milliseconds": 1000
}
```

To space actions in time, for example a warning light before an alarm, send the second write from a client.

## Transforms

Transforms modify the trigger value before it is written by a `set_from_trigger` action. Five transform types are available.

### identity

Passes the value through unchanged. This is the default when no transform is specified.

```json
{"type": "identity"}
```

### scale

Multiplies the value by `factor` and adds `offset`. Useful for unit conversions.

```json
{"type": "scale", "factor": 1.8, "offset": 32}
```

Formula: `output = (input * factor) + offset`

### clamp

Constrains the value to a range.

```json
{"type": "clamp", "min": 0.0, "max": 100.0}
```

Values below `min` become `min`; values above `max` become `max`.

### threshold

Outputs `true` if the input is greater than `value` and `false` otherwise.

```json
{"type": "threshold", "value": 50.0}
```

Other outputs are not supported: a file that sets `above` to anything but `true` or `below` to anything but `false` is refused when it loads.

### invert

Subtracts the value from 1.0. Useful for inverting normalized (0-1) ranges. Give `min` and `max` to invert another range.

```json
{"type": "invert"}
```

Formula: `output = max - (input - min)`, with `min` 0 and `max` 1 unless given.

## Loop Prevention

Rule-generated actions are tagged with the origin `rule:{ruleId}` (`interval:{ruleId}` for an `on_interval` rule). A write or event made by a rule triggers no rules at all, its own or any other, so a rule cannot loop.

For example, if rule `temp-alert` sets `/hvac/fan` to `true`, a rule that triggers on changes to `/hvac/**` does not fire for that write. It fires when a client writes under `/hvac/`.

Rules do not chain: rule A's output never triggers rule B. Give B the trigger of A instead.

## Complete Example

A rules file that monitors temperature, activates a fan, converts to Fahrenheit for display, and sends an alert:

```json
{
  "rules": [
    {
      "id": "temp-alert",
      "name": "High Temperature Alert",
      "enabled": true,
      "trigger": {
        "type": "on_threshold",
        "address": "/sensors/temp",
        "above": 30.0
      },
      "conditions": [
        {"address": "/system/alerts-enabled", "op": "eq", "value": true}
      ],
      "actions": [
        {"type": "set", "address": "/hvac/fan", "value": true},
        {
          "type": "publish",
          "address": "/alerts/high-temp",
          "value": {"source": "temp-alert", "threshold": 30.0}
        },
        {
          "type": "set_from_trigger",
          "address": "/display/temp-f",
          "transform": {"type": "scale", "factor": 1.8, "offset": 32}
        }
      ],
      "cooldown": 60
    },
    {
      "id": "temp-normal",
      "name": "Temperature Normal",
      "enabled": true,
      "trigger": {
        "type": "on_threshold",
        "address": "/sensors/temp",
        "below": 25.0
      },
      "actions": [
        {"type": "set", "address": "/hvac/fan", "value": false}
      ],
      "cooldown": 60
    },
    {
      "id": "heartbeat",
      "name": "System Heartbeat",
      "enabled": true,
      "trigger": {
        "type": "on_interval",
        "seconds": 30
      },
      "actions": [
        {
          "type": "publish",
          "address": "/system/heartbeat",
          "value": {"status": "ok"}
        }
      ]
    }
  ]
}
```

## Next Steps

- [App Config](./app-config.md): declarative scopes and write rules
- [Persistence](./persistence.md): state snapshots and journal
- [Federation](./federation.md): multi-site state sync
