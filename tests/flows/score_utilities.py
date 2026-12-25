"""Verify toolbar trial order, direction and independent checks before scoring."""
import json,sys
from pathlib import Path
from statistics import median

TASKS=[("Activity Monitor","CPU","内存"),("Clock","世界时钟","秒表"),
       ("Font Book","网格视图","列表视图"),("ColorSync Utility","描述文件急救","计算器")]

def score(path):
    rows=[json.loads(line) for line in path.read_text().splitlines()]
    plan=[(i,app,e,[other,start]) for i in range(2) for j,(app,start,other) in enumerate(TASKS)
          for e in (["ff","dp"] if (i+j)%2 else ["dp","ff"])]
    if len(rows)!=len(plan):raise ValueError("missing records")
    for r,(i,app,e,steps) in zip(rows,plan):
        if (r["i"],r["app"],r["engine"])!=(i,app,e):raise ValueError("order")
        if r["passed"]:
            if not (r["ms"]>0 and [s["name"] for s in r["steps"] if s["verified"]]==steps
                    and len(r["steps"])==2):
                raise ValueError("receipt")
        else:
            print("failed",i,e,app,r["error"])
    for app,_,_ in TASKS:
        a,b=[{r["i"]:r["ms"] for r in rows if r["passed"] and r["engine"]==e and r["app"]==app}
             for e in ["dp","ff"]]
        keys=a.keys() & b.keys()
        print(app,len(a),len(b),[round(median(t.values()),2) if t else None for t in [a,b]],
              sum(a[i]<b[i] for i in keys),len(keys))
if __name__=="__main__":
    score(Path(sys.argv[1]))
