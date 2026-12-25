import itertools
import json
import tempfile
import unittest
from unittest.mock import patch
import subprocess
from mac_three import fixture_windows
from pathlib import Path

from score_mac_three import score
from report_mac_pool import report as pool_report, regressions


class WindowLookup(unittest.TestCase):
    def test_only_retries_read_only_session_closure_once(self):
        closed = subprocess.CalledProcessError(1, ["list_windows"], stderr=b'app_session_closed')
        denied = subprocess.CalledProcessError(1, ["list_windows"], stderr=b'accessibility_denied')
        result = b'{"windows":[{"xid":7}]}'
        with patch("mac_three.time.sleep"), patch("sys.stderr"):
            with patch("mac_three.sp.check_output",side_effect=[closed,result]) as lookup:
                self.assertEqual(fixture_windows(),[{"xid":7}])
                self.assertEqual(lookup.call_count,2)
                for call in lookup.call_args_list:
                    self.assertEqual(call.args[0][-1],"list_windows")
            for errors in ([closed,closed],[denied]):
                with patch("mac_three.sp.check_output",side_effect=errors) as lookup:
                    with self.assertRaises(subprocess.CalledProcessError):
                        fixture_windows()
                    self.assertEqual(lookup.call_count,len(errors))


class AppReceipts(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "results"
        self.root.mkdir()
        order = ["dp", "ff", "mini"]
        cases = [dict(group="delay", actions=["Start", "End"], values=["Cedar"], order=order)]
        (self.root / "cases.json").write_text(json.dumps(cases))
        self.rows = []
        for engine in order:
            (self.root / f"0-{engine}.events").write_text("1.2 Start Cedar\n1.5 End Cedar\n")
            self.rows.append(dict(group="delay", i=0, engine=engine, start=1., ready=1.1, error=None,
                                  passed=True, verified=True, traps=0, ms=500., active_ms=400.))

    def run_score(self):
        self.root.with_suffix(".jsonl").write_text("".join(json.dumps(r)+"\n" for r in self.rows))
        return score(self.root)["all"]

    def test_complete(self):
        report = self.run_score()
        self.assertEqual(report["dp"]["active_p50"],400)
        self.assertEqual(report["dp"]["p95"],500)
        self.assertEqual(report["dp_vs_mini"],dict(tie=1))

    def test_failures_retained(self):
        (self.root/"0-dp.events").unlink()
        self.rows[0].update(verified=False,passed=False, ms=None,active_ms=None)
        report=self.run_score()
        self.assertEqual(report["dp"]["n"],1)
        self.assertEqual(report["dp"]["passed"],0)
        self.assertIsNone(report["dp"]["p50"])
        self.assertEqual(report["dp_vs_ff"],{})

        self.assertEqual(report["dp_vs_ff_ms"]["unpaired"],1)
        self.assertIsNone(report["dp_vs_ff_active_ms"]["saved_p50"])

    def test_setup_can_reverse_the_winner(self):
        path = self.root/"cases.json"
        cases = json.loads(path.read_text())
        cases[0]["order"][-1] = "previous"
        path.write_text(json.dumps(cases))
        (self.root/"0-mini.events").rename(self.root/"0-previous.events")
        self.rows[-1].update(engine="previous", start=.95, ready=1.15, ms=550., active_ms=350.)
        result = self.run_score()
        self.assertEqual(result["dp_vs_previous_ms"]["saved_p50"], 50)
        self.assertEqual(result["dp_vs_previous_setup_ms"]["saved_p50"], 100)
        self.assertEqual(result["dp_vs_previous_active_ms"]["saved_p50"], -50)
        self.assertEqual(result["dp_vs_previous_active_ms"]["loss"], 1)
        self.assertEqual(result["previous_vs_ff_ms"]["loss"], 1)

    def test_three_pooled_modes(self):
        path=self.root/"cases.json"
        cases=json.loads(path.read_text())
        cases[0]["order"]=["warm","ff","keys"]
        path.write_text(json.dumps(cases))
        for row,name in zip(self.rows,cases[0]["order"]):
            if row["engine"]!=name:
                (self.root/("0-"+row["engine"]+".events")).rename(self.root/("0-"+name+".events"))
                row["engine"]=name
        result=self.run_score()
        self.assertEqual(result["warm_vs_ff"],dict(tie=1))
        self.assertEqual(result["keys_vs_ff"],dict(tie=1))
        self.assertNotIn("dp",result)

    def test_three_way_report_requires_balanced_order(self):
        path = self.root/"cases.json"
        output = self.root.parent/"report"
        base = json.loads(path.read_text())[0]
        tasks, rows = [], []
        for i, order in enumerate(itertools.permutations(["warm","previous","ff"])):
            group = ["single","pair","triple","steps","move","delay"][i]
            tasks.append(dict(base, fields=["Field"], shift="0", group=group, order=order))
            for engine in order:
                (self.root/f"{i}-{engine}.events.positions").write_text("[[155,275]]")
                (self.root/f"{i}-{engine}.events").write_text("1.2 Start Cedar\n1.5 End Cedar\n")
                rows.append(dict(self.rows[0], i=i, group=group, engine=engine))
        path.write_text(json.dumps(tasks))
        self.root.with_suffix(".jsonl").write_text("".join(json.dumps(r)+"\n" for r in rows))
        stats = pool_report(self.root,output)
        self.assertEqual(stats["all"]["warm_vs_previous_ms"]["tie"], 6)
        self.assertEqual(len(output.with_suffix(".csv").read_text().splitlines()), 19)
        self.assertIn("Freefall", output.with_suffix(".md").read_text())
        for i, case in enumerate(tasks):
            case["order"] = ["named" if e=="warm" else e for e in case["order"]]
            for suffix in (".events",".events.positions"):
                (self.root/f"{i}-warm{suffix}").rename(self.root/f"{i}-named{suffix}")
        for r in rows:
            if r["engine"]=="warm":
                r["engine"]="named"
        path.write_text(json.dumps(tasks))
        self.root.with_suffix(".jsonl").write_text("".join(json.dumps(r)+"\n" for r in rows))
        self.assertEqual(pool_report(self.root,output)["all"]["named_vs_ff_ms"]["tie"],6)
        (self.root/"2-named.events.positions").write_text("[[215,275]]")
        with self.assertRaisesRegex(ValueError, "layout"):
            pool_report(self.root,output)
        path.write_text(json.dumps(tasks[:-1]))
        with self.assertRaisesRegex(ValueError, "orderings"):
            pool_report(self.root,output)

    def test_stage_gate_rejects_regressions_even_with_fast_overall(self):
        old = dict(n=18, passed=18, traps=0, p50=10, p95=20, active_p50=8, active_p95=18)
        new = dict(old, p50=5, active_p50=3)
        sample = {k:dict(named=old,staged=new.copy()) for k in ("all","move","delay")}
        self.assertEqual(regressions(sample,"staged","named"),[])
        sample["move"]["staged"]["active_p95"]=19
        sample["delay"]["staged"]["passed"]=17
        self.assertEqual(regressions(sample,"staged","named"),["move.active_p95","delay.incomplete"])
        sample["all"]["staged"]["traps"]=1
        self.assertIn("all.incomplete",regressions(sample,"staged","named"))

    def test_staged_routes_and_order(self):
        tasks, rows = [], []
        for group in ("steps","move","delay"):
            for order in itertools.permutations(("ff","staged","named")):
                i=len(tasks)
                tasks.append(dict(group=group, order=order, fields=["City"], actions=["Start","End"],
                                  values=["Cedar"], shift="0"))
                for engine in order:
                    (self.root/f"{i}-{engine}.events.positions").write_text("[[155,275]]")
                    (self.root/f"{i}-{engine}.events").write_text("1.2 Start Cedar\n1.5 End Cedar\n")
                    via = {"ff":[], "named":["ax_press"]*2,"staged":["focused_key"]*2}
                    rows.append(dict(self.rows[0],i=i,engine=engine,group=group,methods=via[engine]))

        def evaluate():
            (self.root/"cases.json").write_text(json.dumps(tasks))
            self.root.with_suffix(".jsonl").write_text("".join(json.dumps(r)+"\n" for r in rows))
            return pool_report(self.root,self.root.parent/"report")
        self.assertEqual(evaluate()["all"]["staged_vs_named_ms"]["tie"],18)
        rows[1]["methods"].pop()
        with self.assertRaisesRegex(ValueError,"missing action"):
            evaluate()
        rows[1]["methods"].append("focused_key")
        rows[2]["methods"][0]="focused_key"
        with self.assertRaisesRegex(ValueError,"unexpected action"):
            evaluate()
        tasks[1]["order"]=tasks[0]["order"]
        with self.assertRaisesRegex(ValueError,"unbalanced"):
            evaluate()

    def test_untruthful_receipt(self):
        for data in ("1.2 Start Wrong\n1.5 End Cedar\n", "1.2 Start Cedar\n1.4 Trap Cedar\n1.5 End Cedar\n",
                     "1.2 Start Cedar\n1.5 End Cedar\n1.6 End Cedar\n", "1.6 Start Cedar\n1.5 End Cedar\n"):
            (self.root/"0-dp.events").write_text(data)
            with self.assertRaises(ValueError):
                self.run_score()

    def test_ready_cannot_follow_first_button(self):
        self.rows[0].update(ready=1.3, active_ms=200.)
        with self.assertRaisesRegex(ValueError,"setup mismatch"):
            self.run_score()

    def test_missing_pair_or_forged_time(self):
        self.rows[1]["ms"]=123
        with self.assertRaises(ValueError):
            self.run_score()
        self.rows.pop(1)
        with self.assertRaises(ValueError):
            self.run_score()


if __name__ == "__main__":
    unittest.main()
