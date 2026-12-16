import importlib.util
import sqlite3
import json
import tempfile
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

    def test_distribution_and_layout(self):
        self.assertEqual(pilot.distribution(range(1,101))["p95_ms"],95)
        self.assertIsNone(pilot.distribution([])["p50_ms"])
        with self.assertRaises(ValueError):
            pilot.disabled_config("browser.enabled=true\n")


if __name__=="__main__":
    unittest.main()
