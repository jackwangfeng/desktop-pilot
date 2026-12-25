"""Run from a dedicated macOS lab containing DPReceiptFixture.app."""
from mac_apps import DP, proc, call, send, ENV
from contextlib import ExitStack
import subprocess as sp
import json
import time

def trial(case, error):
    app=sp.Popen(["./DPReceiptFixture.app/Contents/MacOS/DPReceiptFixture",case],stdout=sp.PIPE,text=True)
    try:
        for _ in range(25):
            time.sleep(.1)
            windows=json.loads(sp.check_output([DP,"--local","list_windows"],timeout=4))["windows"]
            matches=[w for w in windows if w["pid"]==app.pid and w["title"]=="DPReceiptFixture"]
            if len(matches)==1:
                break
        w,=matches
        time.sleep(.2)
        with ExitStack() as ctx:
            p=proc(ctx,[DP,"--local","native-pool","--write","session"],ENV)
            call(p,op="route",pid=app.pid,xid=w["xid"],title=w["title"])
            cmd=dict(op="perform_named",action="invoke",name="Next")
            call(p,**cmd)
            result=json.loads(send(p,dict(cmd,after_label="After")))
            time.sleep(.12)
    finally:
        app.terminate()
        events=app.communicate(timeout=5)[0].splitlines()
    print(case,result,events,flush=True)
    assert result["ok"]==(error is None) and result.get("error")==error
    assert events==["tap"]*(1 if error else 2)

if __name__=="__main__":
    if not __debug__:raise RuntimeError("assertions required")
    for case,error in [("stable",None),("move",None),("duplicate","ambiguous_control"),
                       ("disabled","control_not_ready"),("labelTwin","receipt_mismatch"),
                       ("replaceLabel","receipt_mismatch")]:
        trial(case,error)
