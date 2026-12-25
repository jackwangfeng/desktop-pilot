"""Reconstruct per-stage scores. Require complete paired attempts and disk copies."""
import csv
import json
import sys
from pathlib import Path
from statistics import median


def score(root,output,tag='chainA'):
    def read(name):
        return [json.loads(s) for s in (root/(name+".out")).read_text().splitlines()]
    def order(n):
        return [(i,m) for i in range(n) for m in (["dp","ff"] if i%2==0 else ["ff","dp"])]
    def require(ok,reason):
        if not ok: raise ValueError(reason)
    pipeline=read(tag)
    tasks=["calc","code","pdf","text"]
    require([(r["i"],r["engine"],r["task"]) for r in pipeline] ==
        [(i,m,k) for i,m in order(8) for k in tasks],"missing or reordered task")
    rows=[]
    for i,m in order(8):
        chain=[r for r in pipeline if (r["i"],r["engine"])==(i,m)]
        digit=str(i+1)
        require(chain[0]["digit"]==digit,"calculator")
        require(chain[-1]["persisted"] and
            (root/f"DPBench103-{tag}-{i}-{m}.txt").read_text()=="BenchOrion"+digit,"document")
        for r,seq in zip(chain,[[digit,"删除"],["结果","日志","描述"],["高亮标记"]*2,["First Text View"]]):
            actions=r["attempts"]
            require([a["action"] for a in actions]==seq and r["passed"] and
                all(a["posted"] and a["verified"] and 0<=a["active_ms"]<=a["total_ms"] for a in actions),
                "bad action or receipt")
            for metric in ("total_ms","active_ms"):
                require(round(sum(a[metric] for a in actions),2)==r[metric],"incorrect timing")
            rows.append(r)
        rows.append(dict(task="chain",engine=m,i=i,passed=True,
                    **{k:round(sum(r[k] for r in chain),2) for k in ["active_ms","total_ms","wall_ms"]}))
    for tag,count in ([("webA",8),("folderA",2)] if tag=="chainA" else []):
        samples=read(tag)
        require([(r["i"],r["engine"]) for r in samples]==order(count),"missing pair "+tag)
        for r in samples:
            if tag=="webA":
                if r["passed"]:
                    require(r["steps"]==4 and r["verified"] and r["submits"]==1 and r["field_check"]==["correct"]*3,
                            "bad web receipt")
                r.update(task="chrome",total_ms=r.get("ms"))
            elif r["passed"]:
                require([a["action"] for a in r["attempts"]]==["列表视图","分栏视图"]
                        and all(a["posted"] and a["verified"] for a in r["attempts"]),"bad folder receipt")
            rows.append(r)
    with output.open("w",encoding="utf-8",newline="") as f:
        w=csv.DictWriter(f,["task","i","engine","passed","total_ms","active_ms","wall_ms","error"],
                         extrasaction="ignore",lineterminator="\n")
        w.writeheader()
        w.writerows(rows)
    results={}
    for key in tasks+["chain","chrome","folder"]:
        batch=[r for r in rows if r["task"]==key]
        if not batch:continue
        d=results[key]={}
        for engine in ["dp","ff"]:
            subset=[r for r in batch if r["engine"]==engine]
            d[engine]=dict(n=len(subset),passed=sum(r["passed"] for r in subset))
        for k in ["total_ms","active_ms","wall_ms"]:
            pairs=[{r["i"]:r[k] for r in batch if r["engine"]==e and r["passed"] and k in r}
                   for e in ["dp","ff"]]
            a,b=pairs
            valid=a.keys()&b.keys()
            if valid:
                d[k]=dict(medians=[round(median(t[i] for i in valid),1) for t in pairs],
                    wins=sum(a[i]<b[i] for i in valid),losses=sum(a[i]>b[i] for i in valid),
                    ties=sum(a[i]==b[i] for i in valid),matched=len(valid))
    return results


if __name__=="__main__":
    print(json.dumps(score(Path(sys.argv[1]),Path(sys.argv[2]),*sys.argv[3:]),indent=2))
