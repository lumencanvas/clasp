#!/usr/bin/env python3
"""One markdown table per stage directory of results.

    summarize.py tools/clasp-bench/results/2026-12-16-a

Each run directory holds result.json (clasp-bench), intervals.jsonl (a line
per second) and, on a single target, target.jsonl (the monitor's samples).
CPU and steal are averaged over the measured window; memory per connection
is (peak - first sample) / open connections. Samples outside the run (from
a monitor left running, or an earlier try) are ignored; `--trim` also
removes them from each target.jsonl.
"""

import json
import sys
from pathlib import Path


def lines(path):
    if not path.exists():
        return []
    out = []
    for line in path.read_text().splitlines():
        try:
            out.append(json.loads(line))
        except json.JSONDecodeError:
            pass
    return out


def window(result, intervals):
    """Unix start and end of the measured window."""
    s = result["scenario"]
    start = result["started_unix"]
    run = [l for l in intervals if l.get("phase") == "run"]
    if run and s["kind"] in ("fanout", "fanin", "rooms"):
        begin = start + run[0]["t_secs"] - 1 + s.get("warmup_secs", 0)
        return begin, begin + s["duration_secs"]
    return start, start + result["elapsed_secs"]


def own_samples(result, samples, slack=15.0):
    """The monitor's samples from this run alone. A monitor that was not
    stopped kept appending, and a retried run appended to the same file."""
    start = result["started_unix"]
    end = start + result["elapsed_secs"]
    return [x for x in samples if start - slack <= float(x["t"]) <= end + slack]


def target_stats(samples, begin, end):
    if not samples:
        return {}
    inside = [x for x in samples if begin <= float(x["t"]) <= end] or samples
    first, last = inside[0], inside[-1]
    secs = max(float(last["t"]) - float(first["t"]), 1e-9)
    hz = first.get("hz", 100)

    def cpu_pct(key):
        return 100.0 * (last[key] - first[key]) / hz / secs

    total = lambda x: sum(x["cpu"].values())
    dt = total(last) - total(first)
    steal = 100.0 * (last["cpu"]["steal"] - first["cpu"]["steal"]) / dt if dt else 0.0
    busy = 100.0 * (dt - (last["cpu"]["idle"] - first["cpu"]["idle"])) / dt if dt else 0.0
    return {
        "relay_cpu": cpu_pct("relay_ticks"),
        "caddy_cpu": cpu_pct("caddy_ticks"),
        "busy": busy,
        "steal": steal,
        "relay_first_kb": samples[0]["relay_rss_kb"],
        "relay_peak_kb": max(x["relay_rss_kb"] for x in samples),
        "caddy_first_kb": samples[0]["caddy_rss_kb"],
        "caddy_peak_kb": max(x["caddy_rss_kb"] for x in samples),
        "tcp_peak_kb": 4 * max(x["tcp_mem_pages"] for x in samples),
        "conntrack_peak": max(x["conntrack"] for x in samples),
        "conntrack_max": samples[-1]["conntrack_max"],
        "mem_min_mb": min(x["mem_available_kb"] for x in samples) / 1024,
    }


def ms(us):
    return f"{us / 1000:.1f}" if us is not None else ""


def row(name, result, t):
    s = result["scenario"]
    c = result["connects"]
    traffic = result.get("traffic")
    idle = result.get("idle")
    storm = result.get("storm")
    opened = c["ok"]
    cells = {
        "run": name,
        "conns": f"{opened}/{c['attempted']}",
    }
    if traffic:
        lat = traffic["latency_us"]
        cells.update(
            {
                "sent/s": f"{traffic['sent_per_sec']:.0f}",
                "deliv/s": f"{traffic['delivered_per_sec']:.0f}",
                "ratio": f"{100 * traffic['delivery_ratio']:.2f}%",
                "p50 ms": ms(lat["p50"]),
                "p99 ms": ms(lat["p99"]),
                "max ms": ms(lat["max"]),
                "gaps": str(traffic["gaps"]),
                "drops": str(traffic["dropped_publishers"] + traffic["dropped_subscribers"]),
            }
        )
    if idle:
        cells.update(
            {"alive": f"{idle['alive_at_end']}/{idle['open']}", "p99 ms": ms(idle["ping_rtt_us"]["p99"])}
        )
    if storm:
        cells.update(
            {
                "alive": f"{storm['reconnected']}/{opened}",
                "p99 ms": ms(storm["reconnect_us"]["p99"]),
                "max ms": f"all in {storm['all_back_secs']:.1f} s",
            }
        )
    if t:
        cells.update(
            {
                "relay CPU": f"{t['relay_cpu']:.0f}%",
                "steal": f"{t['steal']:.1f}%",
                "relay MB": f"{t['relay_peak_kb'] / 1024:.0f}",
                "relay KB/conn": f"{(t['relay_peak_kb'] - t['relay_first_kb']) / max(opened, 1):.1f}",
                "kernel TCP KB/conn": f"{t['tcp_peak_kb'] / max(opened, 1):.1f}",
            }
        )
        if t["caddy_peak_kb"]:
            cells.update(
                {
                    "caddy CPU": f"{t['caddy_cpu']:.0f}%",
                    "caddy KB/conn": f"{(t['caddy_peak_kb'] - t['caddy_first_kb']) / max(opened, 1):.1f}",
                }
            )
        if t["conntrack_peak"] >= 0:
            cells["conntrack"] = f"{t['conntrack_peak']}/{t['conntrack_max']}"
        cells["free MB"] = f"{t['mem_min_mb']:.0f}"
    cells["client CPU"] = f"{result['client']['cpu_per_sec']:.2f}"
    return cells


COLUMNS = [
    "run", "conns", "sent/s", "deliv/s", "ratio", "alive", "p50 ms", "p99 ms", "max ms",
    "gaps", "drops", "relay CPU", "steal", "relay MB", "relay KB/conn",
    "kernel TCP KB/conn", "caddy CPU", "caddy KB/conn", "conntrack", "free MB", "client CPU",
]


def main():
    trim = "--trim" in sys.argv
    stage = Path([a for a in sys.argv[1:] if a != "--trim"][0])
    rows = []
    for run in sorted(p for p in stage.iterdir() if p.is_dir()):
        result_path = run / "result.json"
        if not result_path.exists():
            rows.append({"run": run.name, "conns": "no result"})
            continue
        result = json.loads(result_path.read_text())
        if trim and (run / "target.jsonl").exists():
            keep = own_samples(result, lines(run / "target.jsonl"))
            (run / "target.jsonl").write_text("".join(json.dumps(x) + "\n" for x in keep))
        intervals = lines(run / "intervals.jsonl")
        begin, end = window(result, intervals)
        t = target_stats(own_samples(result, lines(run / "target.jsonl")), begin, end)
        rows.append(row(run.name, result, t))
    used = [c for c in COLUMNS if any(c in r for r in rows)]
    print("| " + " | ".join(used) + " |")
    print("|" + "---|" * len(used))
    for r in rows:
        print("| " + " | ".join(r.get(c, "") for c in used) + " |")


if __name__ == "__main__":
    main()
