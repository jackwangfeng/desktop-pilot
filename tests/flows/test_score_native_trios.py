import copy
import json
from pathlib import Path
import tempfile
import unittest

from mac_native_trios import schedule
from score_native_trios import stats,score


class TestScore(unittest.TestCase):
    def test_design(self):
        from collections import Counter
        counts=Counter((len(num),order) for num,order in schedule())
        self.assertEqual(len(counts),18)
        for (n,_),count in counts.items():
            self.assertEqual(count,4 if n==3 else 1)

    def test_p95_and_ties(self):
        result=stats([dict(new_ms=i,ff_ms=i,old_ms=5) for i in range(1,25)],"ms")
        self.assertEqual(result["new"]["p95"],23)
        self.assertEqual(result["vs_ff"]["ties"],24)
        self.assertEqual(result["vs_ff"]["sign_p"],1)
        self.assertEqual(result["vs_old"]["wins"],4)

    def test_mutations(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            (root/"demo.sha").write_text("{}")
            rows=[]
            for i,(digits,order) in enumerate(schedule()):
                for a in order:
                    engine="ff" if a=="ff" else "dp"
                    calc=[]
                    state=""
                    for k in list(digits)+["删除"]*len(digits):
                        step=dict(action=k,verified=True,posted=True,via="ax_press",active_ms=1,total_ms=2)
                        if state:step["after"]=state
                        state=state[:-1] if k=="删除" else state+k
                        calc.append(step)
                    for task,steps in [("calc",calc),("text",[dict(action="First Text View",via="text",
                                   posted=True,verified=True,active_ms=1,total_ms=2)])]:
                        rows.append(dict(actor=a,engine=engine,task=task,i=i,attempts=steps,digit=digits,
                                         persisted=True,passed=True,active_ms=len(steps),
                                         total_ms=2*len(steps),wall_ms=100))
                    path=root/f"DPBench103-demo{a}-{i}-{engine}.txt"
                    path.write_bytes(("Bench校验"+digits).encode())
            def run(data):
                (root/"demo.out").write_text("".join(json.dumps(r)+"\n" for r in data))
                score(root,"demo",root/"data.csv")
            run(rows)
            for mutate in (lambda r:r.pop(),lambda r:r.reverse(),
                           lambda r:r[0].update(passed=False),
                           lambda r:r[0]["attempts"][0].update(verified=False),
                           lambda r:r[0]["attempts"][0].update(action="wrong"),
                           lambda r:r[0].update(total_ms=0),
                           lambda r:next(x for x in r if x["actor"]=="new")["attempts"][1].update(after="wrong")):
                bad=copy.deepcopy(rows)
                mutate(bad)
                with self.assertRaises(ValueError):run(bad)
            path.write_text("wrong")
            with self.assertRaises(ValueError):run(rows)

if __name__=="__main__":
    unittest.main()
