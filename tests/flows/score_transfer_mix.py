"""Rescore case order, receipts, repeated keys and persisted bytes before reporting times."""
from pathlib import Path
from statistics import median
from math import ceil
from mac_transfer_mix import schedule
import csv,json,sys

def require(value,info):
    if not value:
        raise ValueError(info)

def score(root,tag,dest):
    rows=[json.loads(s) for s in (root/(tag+".out")).read_text().splitlines()]
    require(len(rows)==len(schedule())*4,"incomplete run")
    it=iter(rows)
    data=[]
    for i,(seq,first) in enumerate(schedule()):
        pair=dict(i=i,input=seq,first=first)
        for engine in [first,"dp" if first=="ff" else "ff"]:
            calc,text=next(it),next(it)
            expected=[*seq]+["删除"]*len(seq)
            prev=[seq[:j] for j in range(1,len(seq)+1)]+[seq[:j] for j in reversed(range(1,len(seq)))]
            for row,task,actions in [(calc,"calc",expected),(text,"text",["First Text View"])]:
                require((row["i"],row["engine"],row["task"],row["passed"])==(i,engine,task,True),"case")
                steps=row["attempts"]
                require([s["action"] for s in steps]==actions,"step")
                for s in steps:
                    require(s["verified"] and s["posted"] and 0<s["active_ms"]<=s["total_ms"],"receipt")
                    if engine=="dp":
                        require(s["via"]==("ax_press" if task=="calc" else "text"),"path")
                for metric in ["active_ms","total_ms"]:
                    require(round(sum(s[metric] for s in steps),2)==row[metric],"time")
            if engine=="dp":
                require([s.get("after") for s in calc["attempts"]]==[None]+prev,"missing transition")
            require(calc["digit"]==seq and text["persisted"],"copy")
            path=root/f"DPBench103-{tag}-{i}-{engine}.txt"
            require(path.read_bytes()==("Bench校验"+seq).encode(),"saved file")
            for metric in ["total_ms","active_ms","wall_ms"]:
                pair[engine+"_"+metric]=round(calc[metric]+text[metric],2)
        data.append(pair)
    with dest.open("w",newline="") as f:
        w=csv.DictWriter(f,list(data[0]),lineterminator="\n")
        w.writeheader()
        w.writerows(data)
    for n in [1,2,3,0]:
        for metric in ["total_ms","wall_ms","active_ms"]:
            d,f=[[r[e+"_"+metric] for r in data if n==0 or len(r["input"])==n] for e in ["dp","ff"]]
            print(n,metric,[(round(median(t),2),sorted(t)[ceil(len(t)*.95)-1]) for t in [d,f]],
                  sum(x<y for x,y in zip(d,f)),sum(x>y for x,y in zip(d,f)))

if __name__=="__main__":
    score(Path(sys.argv[1]),sys.argv[2],Path(sys.argv[3]))
