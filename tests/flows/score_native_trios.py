"""Independently check the action history, saved bytes, order and paired latencies."""
from pathlib import Path
from statistics import median
from math import ceil, comb
import csv
import hashlib
import json
import sys
from mac_native_trios import ACTORS, schedule

def require(ok, reason):
    if not ok:
        raise ValueError(reason)

def stats(pairs, metric):
    def summarize(values):
        return dict(median=round(median(values), 2), p95=sorted(values)[ceil(.95*len(values))-1],
                    maximum=max(values))
    values = {a:[row[a+"_"+metric] for row in pairs] for a in ACTORS}
    out = {a:summarize(v) for a,v in values.items()}
    for ref in ("old","ff"):
        differences = [x-y for x,y in zip(values["new"],values[ref])]
        wins = sum(d < 0 for d in differences)
        losses = sum(d > 0 for d in differences)
        n = wins + losses
        p = min(1, 2*sum(comb(n,k) for k in range(min(wins,losses)+1))/2**n)
        out["vs_"+ref] = dict(wins=wins, losses=losses, ties=len(pairs)-n,
                              paired_median_ms=round(median(differences),2), sign_p=p)
    return out

def score(root, tag, dest):
    manifest = json.loads((root/(tag+".sha")).read_text())
    for path,digest in manifest.items():
        if path.endswith(".py"):
            require(hashlib.sha256(Path(__file__).with_name(Path(path).name).read_bytes()).hexdigest()==digest,
                    "driver changed")
    rows = [json.loads(s) for s in (root/(tag+".out")).read_text().splitlines()]
    require(len(rows)==len(schedule())*6, "missing or extra rows")
    data = []
    it = iter(rows)
    for i,(digits,order) in enumerate(schedule()):
        pair = dict(i=i, digits=digits, order="/".join(order))
        for a in order:
            engine = "ff" if a=="ff" else "dp"
            calc, text = next(it), next(it)
            n = len(digits)
            for row,task,labels in [(calc,"calc",[*digits]+["删除"]*n),(text,"text",["First Text View"])]:
                require((row["actor"],row["engine"],row["task"],row["i"],row["passed"])==
                        (a,engine,task,i,True), "ordering or application failure")
                steps=row["attempts"]
                require([s["action"] for s in steps]==labels,"wrong actions")
                for s in steps:
                    require(s["posted"] and s["verified"] and 0<s["active_ms"]<=s["total_ms"],"bad receipt")
                    if engine=="dp":
                        require(s["via"]==("ax_press" if task=="calc" else "text"),"changed path")
                for metric in ["total_ms","active_ms"]:
                    require(round(sum(s[metric] for s in steps),2)==row[metric],"invalid step timing")
                require(row["wall_ms"]>=row["total_ms"],"invalid wall time")
            if engine=="dp":
                prev=[None]+[digits[:j] for j in range(1,n+1)]+[digits[:j] for j in reversed(range(1,n))]
                require([s.get("after") for s in calc["attempts"]]==prev,"invalid label history")
            require(calc["digit"]==digits and text["persisted"],"transfer")
            path=root/f"DPBench103-{tag}{a}-{i}-{engine}.txt"
            require(path.read_bytes()==("Bench校验"+digits).encode(),"wrong saved content")
            for metric in ["total_ms","active_ms","wall_ms"]:
                pair[a+"_"+metric]=round(calc[metric]+text[metric],2)
            pair[a+"_calc"]=calc["total_ms"]
            pair[a+"_text"]=text["total_ms"]
        data.append(pair)
    with dest.open("w",newline="") as f:
        writer=csv.DictWriter(f,list(data[0]),lineterminator="\n")
        writer.writeheader()
        writer.writerows(data)
    report={}
    for length in (1,2,3,0):
        subset=[r for r in data if not length or len(r["digits"])==length]
        report[length]={metric:stats(subset,metric) for metric in
                        ["total_ms","active_ms","wall_ms","calc","text"]}
    return report

if __name__=="__main__":
    print(json.dumps(score(Path(sys.argv[1]),sys.argv[2],Path(sys.argv[3])),indent=2))
