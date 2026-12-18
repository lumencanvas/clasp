#!/usr/bin/env python3
"""Tables from a stage V2 results directory: one per scenario, one row per
server. Server CPU is in cores (of 2) over the measured window; memory is the
server's RSS in the middle of the window; host busy is the target's
whole CPU (both vCPUs) over the window, so 100% is saturated, and for idle runs the growth
from before connecting, per connection. A run done again for steal shows
the second run.

    summarize-v2.py tools/clasp-bench/results/2026-12-18-v2 > SUMMARY.md
"""
import json
import os
import sys

ROOT = sys.argv[1]
SERVERS = ["clasp-mqtt", "mosquitto", "emqx", "nanomq", "clasp-ws", "centrifugo"]
SCENARIOS = ["idle-20k", "fanout-50k", "fanout-100k", "rooms-1k", "rooms-5k", "fanin-25k"]


def load(server, name):
    for suffix in ("-again", ""):
        base = os.path.join(ROOT, server, name + suffix)
        if os.path.exists(base + ".json") and os.path.getsize(base + ".json") > 0:
            report = json.load(open(base + ".json"))
            samples = [json.loads(l) for l in open(base + ".samples.jsonl") if l.strip()]
            return report, samples, bool(suffix)
    return None, None, False


def row(server, report, samples, again):
    before, start, mid, end = samples[0], samples[1], samples[2], samples[-1]
    secs = end["t"] - start["t"]
    cpu = (end["proc_ticks"] - start["proc_ticks"]) / end["hz"] / secs
    total = end["host_total"] - start["host_total"]
    steal = 100.0 * (end["host_steal"] - start["host_steal"]) / total if total else 0.0
    busy = 100.0 * (1 - (end["host_idle"] - start["host_idle"]) / total) if total else 0.0
    l = report["latency_us"]
    connected = report["connected"]
    per_conn = (mid["rss_kb"] - before["rss_kb"]) / connected if connected else 0
    name = server + (" (again)" if again else "")
    if report["options"]["kind"] == "idle":
        return (
            f"| {name} | {connected:,} | {report['open_at_end']:,} | "
            f"{mid['rss_kb'] / 1024:.0f} MB | {per_conn:.1f} KB | {cpu:.2f} | {steal:.1f}% |"
        )
    ratio = 100.0 * report["delivery_ratio"]
    return (
        f"| {name} | {connected:,} | {ratio:.2f}% | {report['delivered_per_sec']:,.0f} | "
        f"{l['p50'] / 1000:.1f} | {l['p99'] / 1000:.1f} | {l['max'] / 1000:.0f} | "
        f"{cpu:.2f} | {busy:.0f}% | {mid['rss_kb'] / 1024:.0f} MB | {steal:.1f}% |"
    )


for scenario in SCENARIOS:
    print(f"\n### {scenario}\n")
    if scenario.startswith("idle"):
        print("| server | connected | open at end | server RSS | per connection | server CPU | steal |")
        print("|---|---|---|---|---|---|---|")
    else:
        print(
            "| server | connected | delivered | per second | p50 ms | p99 ms | max ms "
            "| server CPU | host busy | server RSS | steal |"
        )
        print("|---|---|---|---|---|---|---|---|---|---|---|")
    for server in SERVERS:
        report, samples, again = load(server, scenario)
        if report is None:
            print(f"| {server} | no result |" + " |" * (5 if scenario.startswith("idle") else 9))
            continue
        print(row(server, report, samples, again))
