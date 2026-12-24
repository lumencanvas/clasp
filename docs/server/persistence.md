---
title: Persistence
description: State snapshots, journal persistence, and REPLAY queries
order: 3
---

# Persistence

By default, CLASP state lives in memory and is lost when the relay restarts. Persistence lets you survive restarts and, optionally, query historical data. Three levels are available:

## Three Levels of Persistence

| Level | Flag | Feature Required | What It Does |
|-------|------|------------------|--------------|
| Snapshots | `--persist ./state.json` | None | Periodic dumps of param state to a JSON file, restored on restart |
| Journal (SQLite) | `--journal ./journal.db` | `journal` | Append-only log of writes, REPLAY queries, recent history |
| Journal (DefraDB) | `--journal`, `--journal-backend defra`, `--defra-url` | `defra` | The same, stored in DefraDB, which replicates between nodes via Merkle CRDTs |

Start with snapshots if you just need state to survive restarts. Use the SQLite journal for single-node historical queries. Use DefraDB when you need multi-node state sync. See [DefraDB Integration](../defra/) for the full guide.

## State Snapshots

State snapshots are the simplest persistence option. The relay periodically writes all param state to a JSON file and restores it on startup. Each write goes to a temporary file that then replaces the old one, so a crash mid-write leaves the previous snapshot intact.

```bash
clasp-relay --persist ./state.json --persist-interval 30
```

| Flag | Default | Description |
|------|---------|-------------|
| `--persist` | none | Path of the JSON snapshot file (created if missing) |
| `--persist-interval` | `30` | Seconds between snapshot writes (at least 1) |

How it works:

1. On startup, if the file exists, its params are loaded into memory. Their revisions are not kept: each starts again as a new param's would.
2. Every `persist-interval` seconds, the relay writes a full snapshot of current state to the file.
3. On graceful shutdown, a final snapshot is written.

If the file does not parse at startup, the relay renames it to `<file>.corrupt-<seconds>`, logs an error and starts empty, so nothing overwrites it. See [Operations](../deployment/operations.md#restore) for going back to a backup.

Snapshots do not provide historical queries. Only the latest value of each param is stored. If the relay crashes between intervals, changes since the last snapshot are lost.

## Journal

The journal is an append-only event log. Every state change is recorded as a journal entry with a monotonic sequence number, timestamp, operation type, and data. The journal enables REPLAY queries and keeps a history of recent writes, up to `--journal-max-entries`.

### SQLite Journal

For durable persistence:

```bash
clasp-relay --journal ./journal.db
```

Every SET and PUBLISH is appended to a SQLite database, which survives restarts. On startup the relay restores params from it: the journal's snapshot, then every SET journaled since.

The journal keeps the newest 1,000,000 entries by default (`--journal-max-entries`, `0` for no limit). The relay checks every 5 seconds; past the limit it saves the current params as the journal's snapshot, so a restart still restores every param, then removes the oldest entries.

| Flag | Default | Description |
|------|---------|-------------|
| `--journal` | none | Path to the SQLite journal database |
| `--journal-memory` | off | Keep the journal in memory instead |
| `--journal-max-entries` | `1000000`, or `100000` with `--journal-memory` | Most entries kept; `0` for no limit |

Writes reach the journal through a queue that holds at most 16 MiB. If the journal falls further behind than that, new entries are dropped and the relay logs a warning; the params themselves are not affected until a restart.

### Memory Journal

For development and testing:

```bash
clasp-relay --journal-memory
```

The memory journal is an in-memory SQLite database. It does not survive restarts and keeps the newest 100,000 entries by default. Use it when you want REPLAY queries during development without disk I/O.

## Memory vs SQLite

| | `--journal-memory` | `--journal` |
|---|---|---|
| Durability | Lost on restart | Survives restart |
| Default retention | 100,000 entries | 1,000,000 entries |
| REPLAY queries | Yes | Yes |
| Use case | Development | Production |

Code that embeds the router can also use `MemoryJournal` (a fixed-size ring buffer) or `BatchingSqliteJournal` (groups inserts into one transaction) from `clasp-journal`.

## Journal Entries

Each journal entry contains:

| Field | Type | Description |
|-------|------|-------------|
| `seq` | `u64` | Increasing sequence number |
| `timestamp` | `u64` | Microsecond Unix timestamp |
| `author` | string | Session that wrote it |
| `address` | string | Address written |
| `signal_type` | string | `param`, `event`, `stream`, `gesture` or `timeline` |
| `value` | value | The value written |
| `revision` | `u64` or null | The param's revision after a SET |
| `msg_type` | `u8` | `0x21` for SET, `0x20` for PUBLISH |

## REPLAY Queries

When the journal is enabled, clients can query historical data. A REPLAY request specifies a pattern, time range, and optional signal type filter. Without a journal, REPLAY gets ERROR 501; with auth, its pattern must fall inside one of the token's read scopes (ERROR 301 otherwise).

Typical use cases:

- **Dashboards**: plot historical sensor values over time.
- **Debugging**: replay what happened in the last 5 minutes.
- **Audit trails**: review all writes to a security-sensitive path.

REPLAY sends the journal entries matching the query, oldest first, as SET and PUBLISH messages, leaving out what the session may not read. One REPLAY sends at most 1000 entries: a request with no `limit`, or a larger one, gets 1000. The replayed messages do not carry their journal timestamps, so to read more, split the time range into shorter `from` and `to` windows.

## Compaction

The relay compacts the journal itself to `--journal-max-entries`, as described above. After compaction, REPLAY queries can only return entries that remain.

## Combining Snapshots and Journal

You can use both persistence levels together:

```bash
clasp-relay --persist ./state.json --persist-interval 60 --journal ./journal.db
```

In this configuration the journal restores params first, then the snapshot adds the params the journal does not hold; a param the journal restored keeps the journal's value. The journal also answers historical queries over recent writes.

## Next Steps

- [Rules Engine](./rules.md): server-side reactive automation
- [Federation](./federation.md): multi-site state sync
- [Production Checklist](../deployment/production-checklist.md): deployment considerations
