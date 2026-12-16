#!/usr/bin/env python3
"""Read-only pilot measurements and offline rollback rehearsal on a fresh private copy."""
import argparse
import json
import math
import os
from pathlib import Path
import re
import sqlite3
import tomllib


def distribution(samples):
    values = sorted(x for x in samples if x >= 0)
    if not values:
        return {"n": 0, "p50_ms": None, "p95_ms": None}
    return {"n": len(values), "p50_ms": values[math.ceil(len(values)*.50)-1],
            "p95_ms": values[math.ceil(len(values)*.95)-1]}


# Optional offline series supplied by the pilot harness. Never accept free text
# labels, raw event payloads or a status that purports to authorize production.
def pilot_series(lines):
    groups = {}
    kinds = {"queue_ms", "cleanup_ms", "browser_wait_ms", "approval_ms", "model_ms",
             "takeover_ms", "chat_first_ms", "foreground_ms", "approval_foreground_ms",
             "visual_tokens", "cost_micros", "background_per_hour", "late_inputs",
             "double_owners", "unauthorized", "data_leaks", "repeated_effects", "unknown"}
    for line in lines:
        row = json.loads(line)
        if (type(row) is not dict or set(row) != {"phase","metric","value"}
                or row["phase"] not in ("baseline", "pilot") or row["metric"] not in kinds
                or type(row["value"]) is not int or not 0 <= row["value"] < 2**53):
            raise ValueError("invalid pilot sample")
        groups.setdefault(row["phase"], {}).setdefault(row["metric"], []).append(row["value"])

    def stats(samples):
        values = sorted(samples)
        return {"n":len(values),"p50":values[math.ceil(len(values)*.5)-1],
                "p95":values[math.ceil(len(values)*.95)-1],"max":values[-1]}

    out = {p:{k:stats(v) for k,v in rows.items()} for p,rows in groups.items()}
    pilot = out.get("pilot",{})
    base = out.get("baseline",{})
    checks = {k: (pilot[k]["max"] == 0 if k in pilot else None)
              for k in ("approval_foreground_ms","late_inputs","double_owners","unauthorized",
                        "data_leaks","repeated_effects","unknown")}
    takeover = pilot.get("takeover_ms")
    checks["takeover_p95"] = (takeover["p95"] <= 250 if takeover and takeover["n"] >= 30 else None)
    before = base.get("chat_first_ms")
    after = pilot.get("chat_first_ms")
    checks["chat_p95"] = (after["p95"]*10 <= before["p95"]*11
                          if before and before["p95"] and after and before["n"] == after["n"] else None)
    return {"series":out, "thresholds_only":checks, "missing_pilot_metrics":sorted(kinds-set(pilot))}


def metrics(db):
    fields = {
        "unknown": "SELECT count(*) FROM desktop_actions WHERE state IN ('unknown','dispatching')",
        "open_browser": "SELECT count(*) FROM browser_steps WHERE state='started'",
        "live_leases": "SELECT count(*) FROM desktop_leases",
        "pending": "SELECT count(*) FROM desktop_requests WHERE state IN ('queued','reserving','active','releasing')",
        "quarantined": "SELECT count(*) FROM desktop_hosts WHERE state='quarantined'",
        "pending_approvals": "SELECT count(*) FROM approval_requests WHERE category='computer_action' AND status='pending'",
        "pinned_sessions": "SELECT count(*) FROM desktop_pins",
    }
    result = {k: db.execute(sql).fetchone()[0] for k, sql in fields.items()}
    times = {}
    for host, queued, start, end in db.execute("""
        SELECT d.host_pool,d.queued_ms,min(CASE WHEN e.kind='active' THEN e.at_ms END),
               max(CASE WHEN e.kind='completed' THEN e.at_ms END)
        FROM desktop_requests d JOIN desktop_events e ON e.run_id=d.run_id AND e.safe_payload=d.segment_id
        GROUP BY d.request_id"""):
        wait, use = times.setdefault(host, ([], []))
        if start is not None:
            wait.append(start-queued)
            if end is not None:
                use.append(end-start)
    result["host_timings"] = {h: {"queue":distribution(q),"foreground_including_cleanup":distribution(u)}
                              for h,(q,u) in times.items()}
    result["review_required"] = any(result[key] for key in fields)
    return result


def disabled_config(raw):
    # Only rewrite explicit, unambiguous sections. Never echo provider settings.
    parsed = tomllib.loads(raw)
    for key in ("desktop","browser"):
        if key not in parsed:
            continue
        pattern = rf"(?ms)(^\[{key}\][ \t]*\n(?:(?!^\[).)*?^enabled[ \t]*=[ \t]*)(?:true|false)\b"
        raw, n = re.subn(pattern, r"\g<1>false", raw)
        if n != 1:
            raise ValueError("unsupported TOML layout")
        parsed[key]["enabled"] = False
    if tomllib.loads(raw) != parsed:
        raise ValueError("configuration verification failed")
    return raw


def rehearse(source, data, target):
    if metrics(source)["review_required"]:
        raise ValueError("resolve leases, effects, approvals and pinned sessions first")
    target.mkdir(mode=0o700, exist_ok=False)
    cfg = disabled_config((data/"config.toml").read_text())
    (target/"config.toml").write_text(cfg)
    with sqlite3.connect(target/"enterprise_agent.db") as clone:
        source.backup(clone)
        if metrics(clone)["review_required"]:
            raise ValueError("state changed during backup")
        clone.execute("UPDATE desktop_hosts SET state='offline',revision=revision+1")
        clone.commit()
        if clone.execute("PRAGMA integrity_check").fetchall() != [('ok',)] or clone.execute("PRAGMA foreign_key_check").fetchall():
            raise ValueError("backup validation failed")
    (target/"REHEARSAL_ONLY").write_text("Not a full data restore. Keep the service stopped.\n")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("data", type=Path)
    parser.add_argument("--rehearse", type=Path)
    parser.add_argument("--samples", type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    db = args.data/"enterprise_agent.db"
    if not db.is_file() or db.is_symlink():
        raise ValueError("missing database or alias")
    with sqlite3.connect(db.resolve().as_uri()+"?mode=ro",uri=True) as source:
        source.execute("PRAGMA query_only=ON")
        snapshot = metrics(source)
        if args.samples:
            with args.samples.open(encoding="utf8") as lines:
                snapshot.update(pilot_series(lines))
        print(json.dumps(snapshot,sort_keys=True))
        if args.rehearse:
            rehearse(source,args.data,args.rehearse)


if __name__ == "__main__":
    main()
