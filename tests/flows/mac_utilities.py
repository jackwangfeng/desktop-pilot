"""Paired non-destructive toolbar transitions on dedicated Mac test apps."""
from mac_apps import DP, ENV, call, proc, recv, clock, ExitStack
import hashlib,json,os,subprocess as sp,sys,time
from pathlib import Path
APPS=[
 ("Activity Monitor","com.apple.ActivityMonitor","CPU","内存"),
 ("Clock","com.apple.clock","世界时钟","秒表"),
 ("Font Book","com.apple.FontBook","网格视图","列表视图"),
 ("ColorSync Utility","com.apple.ColorSyncUtility","描述文件急救","计算器")]
def line(p,name):
    p.stdin.write(name+"\n")
    p.stdin.flush()
    return recv(p)
def execute(app,pid,engine,i):
    title,bundle,initial,next_name=app
    result=dict(app=title,engine=engine,i=i,passed=False,steps=[])
    try:
        sp.run(["open","-a",title],check=True)
        time.sleep(.45)
        wins=json.loads(sp.check_output([DP,"--local","list_windows"],timeout=5))["windows"]
        matches=[w for w in wins if w["pid"]==pid and w["title"]]
        if len(matches)!=1:raise RuntimeError("window_count_"+str(len(matches)))
        w=matches[0]
        with ExitStack() as ctx:
            c=proc(ctx,["./ucheck",str(pid),bundle])
            if recv(c)!="READY" or line(c,initial)!="YES":raise RuntimeError("initial_state")
            start=clock()
            if engine=="dp":
                env=dict(ENV,PILOT_AX_TOOLBAR_BUNDLE=bundle)
                if os.getenv("BENCH_TOGGLES")=="1" and bundle!="com.apple.ColorSyncUtility":
                    env.update(PILOT_AX_BUTTON_BUNDLE=bundle,PILOT_AX_TOGGLE_KEYS="1")
                p=proc(ctx,[DP,"--local","native-pool","--write","session"],env)
            else:
                p=proc(ctx,["./ffutil",str(pid)])
                if recv(p)!="READY":raise RuntimeError("startup")
            for j,name in enumerate([next_name,initial]):
                step=dict(name=name,verified=False)
                result["steps"].append(step)
                if engine=="dp":
                    if j and not call(p,op="handoff")["released"]:raise RuntimeError("release")
                    expected=next_name if j and bundle=="com.apple.ColorSyncUtility" else w["title"]
                    r=call(p,op="route",pid=pid,xid=w["xid"],title=expected)
                    if (r["xid"],r["pid"])!=(w["xid"],pid):raise RuntimeError("identity")
                    step["via"]=call(p,op="perform_named",action="invoke",name=name)["via"]
                else:
                    reply=line(p,name)
                    if reply!="OK":raise RuntimeError(reply)
                end=clock()+.65
                while line(c,name)!="YES":
                    if clock()>end:raise RuntimeError("no_receipt")
                    time.sleep(.01)
                step["verified"]=True
            result.update(passed=True,ms=round((clock()-start)*1000,2))
    except Exception as e:
        result.update(error=str(e)[:60])
    return result

if __name__=="__main__":
    tag=sys.argv[1]
    ids=list(map(int,sys.argv[3:]))
    assert len(ids)==len(APPS) and tag.isalnum()
    paths=[DP,Path(DP).with_name("libpilot_host.dylib"),"./ucheck","./ffutil",__file__,"mac_apps.py"]
    Path(tag+".sha").write_text(json.dumps({Path(p).name:hashlib.sha256(Path(p).read_bytes()).hexdigest() for p in paths}))
    for i in range(int(sys.argv[2])):
        for j,app in enumerate(APPS):
            for engine in (["dp","ff"] if (i+j)%2==0 else ["ff","dp"]):
                r=execute(app,ids[j],engine,i)
                print(json.dumps(r,ensure_ascii=False),flush=True)
                if not r["passed"] and (len(r["steps"])==2 or r.get("error") in ("no_receipt","outcome_unknown")):
                    sys.exit("partial transition")
