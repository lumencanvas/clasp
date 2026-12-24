---
title: Rules Schema
description: Complete JSON schema for CLASP rules engine
order: 6
---

# Rules Schema

Complete reference for the rules engine JSON file loaded via the `--rules` relay flag. In Rust, `clasp_rules::parse_rules_file` reads the same format, and `Router::with_rules` installs the engine. For a guided walkthrough of building rules, see the examples below.

## Top-Level Structure

A rules file is a JSON object with a single `rules` key containing an array of Rule objects. A bare array of Rule objects is accepted too. The relay refuses to start if any rule does not parse or has an empty id, and names the rule in the error. Give each rule its own id: when two share one, the later replaces the earlier, as in 4.5, and the relay logs a warning (deprecated). `clasp_rules::parse_rules_file` refuses such a file.

```json
{
  "rules": [
    { ... },
    { ... }
  ]
}
```

## Rule Object

| Field        | Type           | Required | Default | Description                                         |
|--------------|----------------|----------|---------|-----------------------------------------------------|
| `id`         | string         | Yes      | none    | Unique identifier for the rule                      |
| `name`       | string         | No       | the id  | Human-readable name                                 |
| `enabled`    | bool           | No       | `true`  | Whether the rule is active                          |
| `trigger`    | Trigger        | Yes      | none    | What causes the rule to evaluate                    |
| `conditions` | Condition[]    | No       | `[]`    | All conditions must be true for actions to execute  |
| `actions`    | RuleAction[]   | Yes      | none    | Actions to execute when triggered and conditions met; at least one |
| `cooldown`   | number         | No       | none    | Minimum seconds between firings (fractions allowed) |

## Triggers

A trigger defines what event causes the rule to evaluate. Exactly one trigger per rule. The `type` field determines the trigger kind.

### on_change

Fires when a parameter matching the glob pattern changes value.

```json
{
  "type": "on_change",
  "pattern": "/lights/*/intensity"
}
```

| Field     | Type   | Required | Description                          |
|-----------|--------|----------|--------------------------------------|
| `type`    | string | Yes      | Must be `"on_change"`                |
| `pattern` | string | Yes      | Glob pattern matching CLASP addresses. Supports `*` (single segment) and `**` (multiple segments). |

### on_threshold

Fires on each write of a numeric value past the threshold to the address. It fires on every such write, not only when the value crosses: a sensor that reports 31, 32, 33 fires the rule three times, so give the rule a `cooldown` to fire it less often. Writes of a value that is not a number do not fire it.

```json
{
  "type": "on_threshold",
  "address": "/sensors/temperature",
  "above": 30.0
}
```

| Field     | Type   | Required | Description                                   |
|-----------|--------|----------|-----------------------------------------------|
| `type`    | string | Yes      | Must be `"on_threshold"`                      |
| `address` | string | Yes      | Exact CLASP address to monitor                |
| `above`   | number | No*      | Fire when the value written is greater than this |
| `below`   | number | No*      | Fire when the value written is less than this |

*At least one of `above` or `below` must be specified. With both, the rule fires when the value is above `above` or below `below`.

### on_event

Fires when an event signal is emitted matching the glob pattern.

```json
{
  "type": "on_event",
  "pattern": "/events/**"
}
```

| Field     | Type   | Required | Description                          |
|-----------|--------|----------|--------------------------------------|
| `type`    | string | Yes      | Must be `"on_event"`                 |
| `pattern` | string | Yes      | Glob pattern matching event addresses |

### on_interval

Fires periodically on a timer, the first time when the relay starts.

```json
{
  "type": "on_interval",
  "seconds": 60
}
```

| Field     | Type   | Required | Description                        |
|-----------|--------|----------|------------------------------------|
| `type`    | string | Yes      | Must be `"on_interval"`            |
| `seconds` | number | Yes      | Interval in seconds between firings, at least 1 |

## Conditions

Conditions are optional guards. When present, all conditions must evaluate to true for the rule's actions to execute. Each condition reads a current parameter value and compares it using an operator. A condition on an address with no value is false.

```json
{
  "address": "/system/mode",
  "op": "eq",
  "value": "live"
}
```

| Field     | Type   | Required | Description                        |
|-----------|--------|----------|------------------------------------|
| `address` | string | Yes      | CLASP address to read              |
| `op`      | string | Yes      | Comparison operator (see below)    |
| `value`   | any    | Yes      | Value to compare against           |

### Comparison Operators

| Operator | Description              | Applicable Types          |
|----------|--------------------------|---------------------------|
| `eq`     | Equal to                 | Numbers, booleans, strings |
| `ne`     | Not equal to             | Numbers, booleans, strings |
| `gt`     | Greater than             | Numbers                   |
| `gte`    | Greater than or equal to | Numbers                   |
| `lt`     | Less than                | Numbers                   |
| `lte`    | Less than or equal to    | Numbers                   |

Both sides must have the same type, or the condition is false. An integer and a float are different types: `"value": 1` does not match a stored `1.0`, so write `1.0` to compare with a float param. Arrays, maps, bytes and null never compare equal.

## Actions

Actions execute sequentially when a rule fires and all conditions pass. The `type` field determines the action kind.

### set

Sets a parameter to a fixed value.

```json
{
  "type": "set",
  "address": "/lights/main/intensity",
  "value": 1.0
}
```

| Field     | Type   | Required | Description             |
|-----------|--------|----------|-------------------------|
| `type`    | string | Yes      | Must be `"set"`         |
| `address` | string | Yes      | Target CLASP address    |
| `value`   | any    | Yes      | Value to set            |

### publish

Sends a PUBLISH to the matching subscribers: an event, unless `signal` names another type.

```json
{
  "type": "publish",
  "address": "/events/alerts/overheat",
  "value": { "source": "temperature-rule" }
}
```

| Field     | Type   | Required | Description              |
|-----------|--------|----------|--------------------------|
| `type`    | string | Yes      | Must be `"publish"`      |
| `address` | string | Yes      | Event address to emit on |
| `value`   | any    | No       | Event payload            |
| `signal`  | string | No       | `event` (default), `stream`, `gesture` or `timeline` |

### set_from_trigger

Copies the value that caused the trigger to fire, optionally applying a transform, and sets it on a target address. With `on_event` the trigger value is the event's value; an `on_interval` trigger has no value, so the target is set to null.

```json
{
  "type": "set_from_trigger",
  "address": "/lights/mirror/intensity",
  "transform": { "type": "scale", "factor": 0.5, "offset": 0 }
}
```

| Field       | Type      | Required | Description                          |
|-------------|-----------|----------|--------------------------------------|
| `type`      | string    | Yes      | Must be `"set_from_trigger"`         |
| `address`   | string    | Yes      | Target CLASP address                 |
| `transform` | Transform | No       | Transform to apply to trigger value; `identity` if not given |

### delay

Accepted, but the relay does not carry it out: every action of a rule runs at once, so a `delay` pauses nothing. To space actions in time, trigger them from a client.

```json
{
  "type": "delay",
  "milliseconds": 1000
}
```

| Field          | Type   | Required | Description                |
|----------------|--------|----------|----------------------------|
| `type`         | string | Yes      | Must be `"delay"`          |
| `milliseconds` | number | Yes      | Pause duration in milliseconds (not applied) |

## Transforms

Transforms modify a numeric value before it is written. Used by the `set_from_trigger` action. A value that is not a number passes through every transform unchanged, and the result of `scale`, `clamp` and `invert` is a float.

### identity

Passes the value through unchanged.

```json
{ "type": "identity" }
```

Input `0.7` produces output `0.7`.

### scale

Applies a linear transformation: `output = value * factor + offset`.

```json
{ "type": "scale", "factor": 1.8, "offset": 32 }
```

| Field    | Type   | Required | Description        |
|----------|--------|----------|--------------------|
| `factor` | number | Yes      | Multiplication factor |
| `offset` | number | No       | Additive offset; `0` if not given |

Input `100` with `factor: 1.8, offset: 32` produces output `212` (Celsius to Fahrenheit).

### clamp

Constrains the value to a range.

```json
{ "type": "clamp", "min": 0, "max": 100 }
```

| Field | Type   | Required | Description    |
|-------|--------|----------|----------------|
| `min` | number | Yes      | Minimum bound  |
| `max` | number | Yes      | Maximum bound  |

Input `150` with `min: 0, max: 100` produces output `100`.

### threshold

Converts a numeric value to `true` when it is greater than the cutoff and `false` otherwise.

```json
{ "type": "threshold", "value": 50 }
```

| Field   | Type   | Required | Description                              |
|---------|--------|----------|------------------------------------------|
| `value` | number | Yes      | Threshold cutoff                         |
| `above` | bool   | No       | Output when input > threshold; only `true` is supported |
| `below` | bool   | No       | Output otherwise; only `false` is supported |

Input `75` with `value: 50` produces `true`; input `50` produces `false`. A file that asks for other outputs is refused when it loads.

### invert

Computes `max - (value - min)`, with `min` 0 and `max` 1 unless given, so by default `1.0 - value`. Useful for inverting normalized (0.0 to 1.0) values.

```json
{ "type": "invert" }
```

Input `0.3` produces output `0.7`. With `{ "type": "invert", "min": 0, "max": 255 }`, input `55` produces `200`.

## Complete Example

A rules file that monitors temperature sensors and mirrors light values:

```json
{
  "rules": [
    {
      "id": "overheat-alert",
      "name": "Overheat Alert",
      "trigger": {
        "type": "on_threshold",
        "address": "/sensors/temperature",
        "above": 80.0
      },
      "conditions": [
        { "address": "/system/mode", "op": "eq", "value": "live" }
      ],
      "actions": [
        {
          "type": "publish",
          "address": "/events/alerts/overheat",
          "value": { "severity": "warning" }
        },
        {
          "type": "set",
          "address": "/lights/warning/intensity",
          "value": 1.0
        }
      ],
      "cooldown": 30
    },
    {
      "id": "mirror-intensity",
      "name": "Mirror Main to Secondary",
      "trigger": {
        "type": "on_change",
        "pattern": "/lights/main/intensity"
      },
      "actions": [
        {
          "type": "set_from_trigger",
          "address": "/lights/secondary/intensity",
          "transform": { "type": "scale", "factor": 0.5, "offset": 0 }
        }
      ]
    },
    {
      "id": "periodic-heartbeat",
      "name": "Heartbeat Event",
      "trigger": {
        "type": "on_interval",
        "seconds": 10
      },
      "actions": [
        {
          "type": "publish",
          "address": "/events/system/heartbeat",
          "value": { "status": "ok" }
        }
      ]
    }
  ]
}
```

## Next Steps

- [App Config Schema](app-config-schema.md): scopes, write rules, and rate limits for the relay server
- [Router Config](router-config.md): embedding a router in Rust with `RouterConfig`
