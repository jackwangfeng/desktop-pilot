"""Paired Mac native-pool startup and operation timings. Fixture only."""
from contextlib import ExitStack
import hashlib
import json
import os
import itertools
import random
from pathlib import Path
import subprocess as sp
import sys
import time

from mac_three import fixture_windows, cases, trial, send, now, FIXTURE, CLI, FF, MINI, execute as reference


def run(root, cli, seed, count, modes):
    root.mkdir(mode=0o700)
    if "staged" in modes:
        # Two new sets of multi-button plans. Balance order within each
        # template. Each trial still launches a fresh unmodified application.
        sample = [c for s in (seed,seed+1) for c in cases(s) if len(c["actions"])>1][:count]
        if not 0 < count <= 60 or len(sample)!=count:
            raise ValueError("expected 1..60 staged tasks")
    else:
        sample = list(cases(seed))[:count]
    if not modes or not set(modes) <= {"ff","mini","cold","warm","named","staged","previous","keys","coldkeys","dp"} or len(set(modes))!=len(modes):
        raise ValueError("unsupported benchmark modes")
    rng=random.Random(seed)
    orders=list(itertools.permutations(modes))
    queues = {}
    for case in sample:
        queue = queues.setdefault(case["group"] if "staged" in modes else "all", [])
        if not queue:
            queue.extend(orders)
            rng.shuffle(queue)
        case["order"] = queue.pop(0)
    (root / "cases.json").write_text(json.dumps(sample))
    files = [cli,cli.with_name("libpilot_host.dylib"), Path(CLI),FIXTURE/"Contents/MacOS/FixtureApp",
             Path(__file__),Path("mac_three.py"),Path(FF),Path(MINI)]
    if "previous" in modes:
        previous = Path(os.environ["PILOT_COMPARE_CLI"]).resolve(strict=True)
        files.extend([previous,previous.with_name("libpilot_host.dylib")])
    (root / "hashes.json").write_text(json.dumps({str(p):hashlib.sha256(p.read_bytes()).hexdigest() for p in files}))
    env = {k:v for k,v in os.environ.items() if not k.startswith("PILOT_")}
    with ExitStack() as stack:
        def launch(ctx, keys, binary=cli):
            options = dict(env)
            if keys:
                options["PILOT_AX_BUTTON_BUNDLE"]="ai.freefall.fixture"
            child=ctx.enter_context(sp.Popen([binary,"--local","native-pool","--write","session"],
                                    env=options, stdin=sp.PIPE, stdout=sp.PIPE, text=True))
            ctx.callback(child.stdin.close)
            return child

        def request(proc, op, **kw):
            t=now()
            r=json.loads(send(proc,json.dumps(dict(op=op,**kw))))
            spans.append([op,round((now()-t)*1000,2),r.get("error")])
            if "via" in r:
                methods.append(r["via"])
            if r["ok"] != True:
                raise ValueError(r["error"])
            return r

        spans=[]
        methods=[]
        workers={}
        for m in modes:
            if m in ("warm","keys","named","staged","previous"):
                workers[m]=launch(stack,m in ("keys","staged"),previous if m=="previous" else cli)
                request(workers[m],"ready")
        (root/"startup.json").write_text(json.dumps(spans))

        def execute(pid, case, mode, ctx):
            if mode in ("ff","mini","dp"):
                return reference(pid,case,mode,ctx)
            (xid,) = [w["xid"] for w in fixture_windows()
                if w["pid"] == pid and w["fits"] and w["title"]=="FixtureApp"]
            before=now()
            proc=workers.get(mode) or launch(ctx,mode=="coldkeys")
            ctx.callback(request,proc,"handoff")
            r=request(proc,"route",pid=pid,xid=xid,title="FixtureApp")
            assert r["pid"]==pid and r["scope"]=="application"
            ready=now()
            plan=list(zip(case["fields"],case["values"]))+[(a,None) for a in case["actions"]]
            for name,value in plan:
                deadline=now()+1.5
                op="invoke" if value is None else "set_text"
                while now()<deadline:
                    if mode in ("named","staged"):
                        try:
                            request(proc,"perform_named",name=name,action=op,
                                    **({} if value is None else {"value":value}))
                            break
                        except ValueError as exc:
                            if str(exc) not in ("control_not_ready","unstable_window"):
                                raise
                            time.sleep(.01)
                            continue
                    try:
                        f=request(proc,"observe",controls_only=True)
                    except ValueError as exc:
                        if str(exc)!="unstable_window":
                            raise
                        time.sleep(.01)
                        continue
                    assert f["window"]["pid"]==pid and f["window"]["xid"]==xid
                    targets=[c for c in f["controls"] if c["name"]==name and op in c["actions"]]
                    if not targets:
                        time.sleep(.01)
                        continue
                    c,=targets
                    request(proc,op,frame=f["frame"],id=c["id"],**({} if value is None else {"value":value}))
                    break
                else:
                    raise TimeoutError("control timeout")
            return before,ready

        for i,case in enumerate(sample):
            for mode in case["order"]:
                methods.clear()
                spans.clear()
                row=trial(root,i,case,mode,execute)
                row["calls"]=spans
                row["methods"]=methods
                print(json.dumps(row),flush=True)


if __name__=="__main__":
    if not __debug__:
        raise RuntimeError("assertions required")
    run(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve(strict=True),
        int(sys.argv[3]),int(sys.argv[4]),sys.argv[5:])
