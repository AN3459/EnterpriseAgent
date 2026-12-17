import importlib.util
import sqlite3
import json
import tempfile
import subprocess
import sys
import unittest
from pathlib import Path

root = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("pilot",root/"deploy/desktop-pilot.py")
pilot = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pilot)


class Pilot(unittest.TestCase):
    def test_rollback_copy_and_uncertain_guard(self):
        with tempfile.TemporaryDirectory() as temp:
            folder=Path(temp)
            config="[browser]\nenabled = true\nslots=2\n[desktop]\nenabled=false\n"
            (folder/"config.toml").write_text(config)
            with sqlite3.connect(folder/"enterprise_agent.db") as db:
                for schema in ["execution.sql","desktop.sql","desktop.sql"]:
                    db.executescript((root/"crates/ea-gateway/src"/schema).read_text())
                pilot.rehearse(db,folder,folder/"copy")
                self.assertTrue((folder/"copy"/"CHECKS_COMPLETE").is_file())
                self.assertEqual((folder/"config.toml").read_text(),config)
                self.assertNotIn("true",(folder/"copy/config.toml").read_text())
                db.execute("INSERT INTO desktop_actions VALUES('a','e','r','q','h',1,1,'digest','pre','unknown',NULL,1,NULL)")
                with self.assertRaises(ValueError):
                    pilot.rehearse(db,folder,folder/"blocked")
                self.assertFalse((folder/"blocked").exists())
                self.assertEqual(pilot.metrics(db)["unknown"],1)

    def test_pilot_gates_do_not_infer_missing_results(self):
        def sample(metric,value,phase="pilot"):
            return json.dumps(dict(phase=phase,metric=metric,value=value))
        rows = [sample("chat_first_ms",100,"baseline"),sample("chat_first_ms",110),
                sample("late_inputs",1)] + [sample("takeover_ms",250)]*29
        checks = pilot.pilot_series(rows)["thresholds_only"]
        self.assertTrue(checks["chat_p95"])
        self.assertIsNone(checks["takeover_p95"])
        self.assertIsNone(checks["double_owners"])
        self.assertFalse(checks["late_inputs"])
        rows.append(sample("takeover_ms",251))
        self.assertTrue(pilot.pilot_series(rows)["thresholds_only"]["takeover_p95"])
        rows[1] = sample("chat_first_ms",111)
        rows.append(sample("takeover_ms",251))
        checks = pilot.pilot_series(rows)["thresholds_only"]
        self.assertFalse(checks["chat_p95"])
        self.assertFalse(checks["takeover_p95"])
        for invalid in (sample("url",0),sample("queue_ms",-1),sample("late_inputs",False),
                        '{"metric":"model_ms","phase":"pilot","value":2,"user":"x"}'):
            with self.assertRaises(ValueError):
                pilot.pilot_series([invalid])

    def test_segment_measurements_are_scoped_and_missing_evidence_fails_check(self):
        with sqlite3.connect(":memory:") as db:
            for schema in ["execution.sql","desktop.sql","desktop.sql"]:
                db.executescript((root/"crates/ea-gateway/src"/schema).read_text())
            self.assertFalse(pilot.measurements_complete(pilot.metrics(db)))
            db.execute("INSERT INTO task_runs VALUES('r','r',NULL,'s','u','b','d',NULL,'human','k','','{}','completed',1,100,0,0,NULL)")
            db.execute("INSERT INTO desktop_requests VALUES('q','r',1,'seg','b','u','mini',1,10,100,'completed',NULL,'',1)")
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute("INSERT INTO desktop_operation_metrics VALUES('q','private text')")
            db.execute("INSERT INTO desktop_operation_metrics VALUES('q','export')")
            for seq,kind,at in [(1,'active',15),(2,'completed',39)]:
                db.execute("INSERT INTO desktop_events VALUES(?,'r',?,NULL,?,'','seg',?)",(str(seq),seq,kind,at))
            snap = pilot.metrics(db)
            op = snap["operations"]["mini"]["export"]
            self.assertEqual(op["queue"]["p95_ms"],5)
            self.assertEqual(op["foreground_including_cleanup"]["p95_ms"],24)
            self.assertFalse(pilot.measurements_complete(snap))
            db.execute("UPDATE desktop_events SET at_ms=2 WHERE kind='completed'")
            self.assertEqual(pilot.metrics(db)["invalid_intervals"],1)
            db.execute("INSERT INTO browser_steps VALUES('r','eff','unknown',NULL)")
            self.assertTrue(pilot.metrics(db)["review_required"])

    def test_local_lookup_requires_completed_review(self):
        action, effect = str(pilot.uuid.uuid4()),str(pilot.uuid.uuid4())
        with sqlite3.connect(":memory:") as db:
            db.executescript((root/"crates/ea-gateway/src/execution.sql").read_text())
            db.executescript((root/"crates/ea-gateway/src/desktop.sql").read_text())
            db.execute("INSERT INTO desktop_actions VALUES(?,'e','r','q','h',1,1,?,'pre','unknown',NULL,1,NULL)",(action,effect))
            with self.assertRaises(ValueError):
                pilot.reviewed_effect(db,action)
            db.execute("UPDATE desktop_actions SET state='reviewed'")
            db.execute("INSERT INTO desktop_reviews VALUES(?,'admin','op','observed',?,2)",(action,'A'*64))
            self.assertEqual(pilot.reviewed_effect(db,action),{"local_effect":effect.upper(),"proof_sha256":'a'*64})

    @unittest.skipUnless(sys.platform == "darwin", "macOS deployment")
    def test_signed_preflight_rejects_missing_designation_and_missing_binary(self):
        tool = root/"deploy/mac-bridge.sh"
        with tempfile.TemporaryDirectory() as temp:
            env = {"PATH":"/usr/bin:/bin:/usr/sbin:/sbin","HOME":temp,"EA_DAEMON_HOME":temp}
            def check():
                return subprocess.run([tool,"verify-pilot",temp+"/test.app"],
                                      env=env, capture_output=True).returncode
            self.assertEqual(check(),77)
            env["EA_DESIGNATED_TEST_MACHINE"] = "wrong-machine-!invalid"
            self.assertEqual(check(),77)
            env["EA_DESIGNATED_TEST_MACHINE"] = subprocess.check_output(
                ["scutil","--get","LocalHostName"],env=env,text=True).strip()
            self.assertNotEqual(check(),0)
            self.assertEqual(list(Path(temp).iterdir()),[])

    def test_distribution_and_layout(self):
        self.assertEqual(pilot.distribution(range(1,101))["p95_ms"],95)
        self.assertIsNone(pilot.distribution([])["p50_ms"])
        with self.assertRaises(ValueError):
            pilot.disabled_config("browser.enabled=true\n")


if __name__=="__main__":
    unittest.main()
