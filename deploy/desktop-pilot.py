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
import uuid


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
        "open_browser": "SELECT count(*) FROM browser_steps WHERE state IN ('started','unknown')",
        "live_leases": "SELECT count(*) FROM desktop_leases",
        "pending": "SELECT count(*) FROM desktop_requests WHERE state IN ('queued','reserving','active','releasing')",
        "quarantined": "SELECT count(*) FROM desktop_hosts WHERE state='quarantined'",
        "pending_approvals": "SELECT count(*) FROM approval_requests WHERE category='computer_action' AND status='pending'",
        "pinned_sessions": "SELECT count(*) FROM desktop_pins",
    }
    result = {k: db.execute(sql).fetchone()[0] for k, sql in fields.items()}
    times = {}
    operations = {}
    invalid = 0
    for host, op, queued, start, end in db.execute("""
        SELECT d.host_pool,coalesce(m.operation,'legacy'),d.queued_ms,min(CASE WHEN e.kind='active' THEN e.at_ms END),
               max(CASE WHEN e.kind='completed' THEN e.at_ms END)
        FROM desktop_requests d JOIN desktop_events e ON e.run_id=d.run_id AND e.safe_payload=d.segment_id
        LEFT JOIN desktop_operation_metrics m USING(request_id)
        GROUP BY d.request_id"""):
        if start is None:
            continue
        if start < queued or (end is not None and end < start):
            invalid += 1
            continue
        if op not in ("inspect","edit_copy","export","legacy"):
            raise ValueError("unknown metric label")
        for target in (times,operations.setdefault(host,{})):
            wait, use = target.setdefault(host if target is times else op, ([], []))
            wait.append(start-queued)
            if end is not None:
                use.append(end-start)
    def summarize(groups):
        return {key: {"queue":distribution(q),"foreground_including_cleanup":distribution(u)}
                for key,(q,u) in groups.items()}
    result["invalid_intervals"] = invalid
    result["host_timings"] = summarize(times)
    result["operations"] = {host:summarize(group) for host,group in operations.items()}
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
    config = data/"config.toml"
    if config.is_symlink() or not config.is_file():
        raise ValueError("missing configuration or alias")
    cfg = disabled_config(config.read_text())
    target.mkdir(mode=0o700, exist_ok=False)
    (target/"REHEARSAL_ONLY").write_text("Not a full data restore. Keep the service stopped.\n")
    (target/"config.toml").write_text(cfg)
    with sqlite3.connect(target/"enterprise_agent.db") as clone:
        source.backup(clone)
        if metrics(clone)["review_required"]:
            raise ValueError("state changed during backup")
        clone.execute("UPDATE desktop_hosts SET state='offline',revision=revision+1")
        clone.commit()
        if clone.execute("PRAGMA integrity_check").fetchall() != [('ok',)] or clone.execute("PRAGMA foreign_key_check").fetchall():
            raise ValueError("backup validation failed")
    (target/"CHECKS_COMPLETE").touch(exist_ok=False)



def measurements_complete(snapshot):
    return (not snapshot["review_required"] and not snapshot["invalid_intervals"]
            and snapshot.get("missing_pilot_metrics") == []
            and bool(snapshot.get("thresholds_only"))
            and all(value is True for value in snapshot["thresholds_only"].values())
            and "background_per_hour" in snapshot["series"].get("baseline",{})
            and any(row["foreground_including_cleanup"]["n"]
                    for row in snapshot["host_timings"].values()))


def reviewed_effect(db, action):
    """Explicit offline operator lookup. Never emit identifiers in the metrics stream."""
    key = str(uuid.UUID(action))
    row = db.execute("""
        SELECT a.intent_digest,r.proof_digest FROM desktop_actions a
        JOIN desktop_reviews r USING(action_id) WHERE a.action_id=? AND a.state='reviewed'
    """, (key,)).fetchone()
    if not row or not re.fullmatch("[a-fA-F0-9]{64}",row[1]):
        raise ValueError("no matching reviewed action")
    return {"local_effect":str(uuid.UUID(row[0])).upper(),"proof_sha256":row[1].lower()}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("data", type=Path)
    parser.add_argument("--rehearse", type=Path)
    parser.add_argument("--samples", type=Path)
    parser.add_argument("--check", action="store_true",
                        help="Return 2 for failed or incomplete measurements. Never enables a channel.")
    parser.add_argument("--review-action", metavar="UUID",
                        help="Map a reviewed native gateway action to the local journal")
    args = parser.parse_args()
    if args.review_action is not None and (args.samples or args.check or args.rehearse):
        parser.error("review lookup must be separate from metrics and rollback")
    os.umask(0o077)
    db = args.data/"enterprise_agent.db"
    if not db.is_file() or db.is_symlink():
        raise ValueError("missing database or alias")
    with sqlite3.connect(db.resolve().as_uri()+"?mode=ro",uri=True) as source:
        source.execute("PRAGMA query_only=ON")
        source.execute("BEGIN")
        if args.review_action is not None:
            print(json.dumps(reviewed_effect(source,args.review_action)))
            return
        snapshot = metrics(source)
        if args.samples:
            with args.samples.open(encoding="utf8") as lines:
                snapshot.update(pilot_series(lines))
        print(json.dumps(snapshot,sort_keys=True))
        source.rollback()
        if args.check and not measurements_complete(snapshot):
            raise SystemExit(2)
        if args.rehearse:
            rehearse(source,args.data,args.rehearse)


if __name__ == "__main__":
    main()
