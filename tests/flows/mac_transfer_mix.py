"""Frozen balanced schedule, known plan. Neither engine receives a cached answer."""
import hashlib,json,os,random,sys
from pathlib import Path

def schedule():
    rng=random.Random(251213)
    cases=[]
    for n in [1,2,3]:
        for first in ["dp","ff"]*4:
            cases.append(("".join(rng.choice("123456789") for _ in range(n)),first))
    rng.shuffle(cases)
    return cases

if __name__=="__main__":
    from mac_apps import run,DP,FF
    tag=sys.argv[1]
    if not __debug__ or not tag.isalnum():sys.exit("bad invocation")
    os.environ.update(BENCH_REUSE="1",BENCH_RECEIPTS="1",BENCH_TRANSFER="1")
    paths=[DP,Path(DP).with_name("libpilot_host.dylib"),FF,"./check","./save",__file__,"mac_apps.py"]
    Path(tag+".sha").write_text(json.dumps({Path(p).name:hashlib.sha256(Path(p).read_bytes()).hexdigest() for p in paths}))
    for i,(seq,first) in enumerate(schedule()):
        for engine in [first, "ff" if first=="dp" else "dp"]:
            value=None
            for key in ["calc","text"]:
                r=run(key,engine,i,tag,value,seq)
                print(json.dumps(r,ensure_ascii=False),flush=True)
                if not r["passed"]:sys.exit("stopped")
                if key=="calc":
                    value=r["digit"]
                    if value!=seq:sys.exit("bad transfer")
