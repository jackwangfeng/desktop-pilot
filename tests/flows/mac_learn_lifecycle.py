"""Authorized Mac lab, isolated FixtureApp only. One shared DP catalog, fresh worker per call."""
import json
import subprocess
import sys
from pathlib import Path

import mac_mini_model
from mac_routines import goal, now
from mac_skills import FIELDS, BIN, run

def dp(kind, mode, out, i, port, xid):
    fields=FIELDS.get(kind, ["Search"])
    buttons=["Apply"] if kind in FIELDS else ["Search"]
    if kind=="Wizard":
        buttons+=["Details","Preview","Finish"]
    values=["Rome","Hazel","Pine"] if kind in FIELDS else ["Hazel"]
    task=dict(goal=goal(kind),allow=dict(set_text=fields,invoke=buttons),
              expect=dict(name="Completed",role="label"))
    model=dict(provider="adaptive",model="coder390",port=port)
    for k,v in [("model",model),("task",task),("values",dict(zip(fields,values)))]:
        (out/k).write_text(json.dumps(v))
    args=[BIN/"pilot-agent","task","model" if i==0 else "offline","--skills",out.parent.parent/"catalog",
          "values","--anchor","label",fields[0],"--write","--window",xid]
    start=now()
    ret=subprocess.run(args,cwd=out,capture_output=True,text=True,timeout=70)
    r=json.loads(ret.stdout)
    (out/f"{i}.json").write_text(ret.stdout)
    num=r.get("requests",r.get("adaptive",{}).get("requests"))
    ok=r["ok"] and (r.get("skill_saved") if not i else r.get("skill_mode")=="replay" and num==0)
    return start,None,r,num,bool(ok)

if __name__=="__main__":
    port=int(sys.argv[1])
    root=Path(sys.argv[2]).resolve()
    root.mkdir(mode=0o700)
    fixture=Path("mini71742/FixtureApp.app").resolve()
    for j,kind in enumerate(["Single","Form","Triple","Wizard"]):
        for actor in ["dp","memory"]:
            (root/kind/actor).mkdir(parents=True)
        for i in range(11 if not j else 3):
            for actor in (["dp","memory"] if (i+j)%2==0 else ["memory","dp"]):
                print("begin",kind,i,actor,flush=True)
                run(kind,actor,root/kind/actor,i,port,fixture,
                    executor=dp if actor=="dp" else mac_mini_model.execute)
