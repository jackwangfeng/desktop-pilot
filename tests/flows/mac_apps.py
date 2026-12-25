"""Mac real app comparison. Run only on the isolated, authorized Chinese desktop."""
import hashlib,json,os,select,subprocess as sp,sys,time,random
from contextlib import ExitStack
from pathlib import Path
from time import monotonic as clock

DP=os.environ["BENCH_DP"]
FF="app/.build/release/freefall-client"
APPS={"calc":"Calculator","pdf":"Preview","code":"Script Editor","folder":"Finder","text":"TextEdit"}
FILES={"pdf":"DPBench103.pdf","code":"DPBench103-code.applescript","folder":"DPBench103"}
ENV={k:v for k,v in os.environ.items() if not k.startswith("PILOT_")}
def recv(p):
    if not select.select([p.stdout],[],[],5)[0]:
        p.kill()
        raise RuntimeError("timeout")
    line=p.stdout.readline()
    if not line: raise RuntimeError("closed_"+str(p.poll()))
    return line.rstrip()
def send(p,o):
    p.stdin.write(json.dumps(o,ensure_ascii=False)+"\n");p.stdin.flush()
    return recv(p)
def call(p,**req):
    r=json.loads(send(p,req))
    if not r["ok"]:raise RuntimeError(r.get("error","unknown"))
    return r
def proc(stack,args,env=ENV):
    child=stack.enter_context(sp.Popen(args,text=True,env=env,stdin=sp.PIPE,stdout=sp.PIPE))
    stack.callback(child.stdin.close)
    return child
def activate(key,file):
    sp.run(["open","-a",APPS[key]]+([file] if file else []),check=True)
    time.sleep(.4)
    for i in range(4):
        wins=json.loads(sp.check_output([DP,"--local","list_windows"],timeout=5))["windows"]
        matches=[w for w in wins if (w["title"]==file if file else w["app"]=="计算器" and w["title"]=="计算器")]
        if len(matches)==1:
            return matches[0]
        time.sleep(.25)
    raise RuntimeError("missing_window")
def steps(key,i):
    digit=str(1+i%9)
    radio="AXRadioButton"
    if key=="calc":
        return ("display","0"),[("AXButton",digit,"display",digit),("AXButton","删除","display","0")]
    if key=="pdf":
        return ("高亮标记","0"),[(radio,"高亮标记","高亮标记",s) for s in ["1","0"]]
    if key=="code":
        return ("描述","1"),[(radio,v,v,"1") for v in ["结果","日志","描述"]]
    if key=="folder":
        return ("分栏视图","1"),[(radio,v,v,"1") for v in ["列表视图","分栏视图"]]
    return ("First Text View",""),[("AXTextArea","First Text View","First Text View","BenchOrion"+str(i))]
def run(key,engine,i,tag,digit=None,sequence=None):
    row=dict(task=key,engine=engine,i=i,attempts=[],passed=False)
    start=clock()
    try:
        file=FILES.get(key)
        if key=="text":
            file=f"DPBench103-{tag}-{i}-{engine}.txt"
            Path(file).touch(exist_ok=False)
        w=activate(key,file)
        initial,plan=steps(key,i)
        transfer=os.environ.get("BENCH_TRANSFER")=="1"
        if sequence and key=="calc":
            assert 1<=len(sequence)<=3 and set(sequence)<=set("123456789")
            plan=[("AXButton",c,"display",sequence[:j+1]) for j,c in enumerate(sequence)]
            plan+=[("AXButton","删除","display",sequence[:j] or "0") for j in reversed(range(len(sequence)))]
        elif transfer and key=="calc":
            a,b=str(1+i%9),str(1+(i*5+3)%9)
            plan=[("AXButton",name,"display",expected) for name,expected in
                  ((a,a),(b,a+b),("删除",a),("删除","0"))]
        if key=="text" and digit:
            plan[0]=(*plan[0][:3],("Bench校验" if transfer else "BenchOrion")+digit)
        with ExitStack() as ctx:
            checker=proc(ctx,["./check",str(w["pid"]),w["title"]])
            if recv(checker)!="READY" or send(checker,initial)!="YES":raise RuntimeError("initial_state")
            reuse=tag=="chainB" or os.environ.get("BENCH_REUSE")=="1"
            env=ENV
            bundles={"code":"com.apple.ScriptEditor2","pdf":"com.apple.Preview"}
            if os.environ.get("BENCH_TOGGLES")=="1" and key in bundles:
                env=dict(ENV,PILOT_AX_BUTTON_BUNDLE=bundles[key],PILOT_AX_TOGGLE_KEYS="1")
            if key=="folder" and os.environ.get("BENCH_TOOLBAR")=="1":
                env=dict(ENV,PILOT_AX_TOOLBAR_BUNDLE="com.apple.finder")
            worker=None
            previous=None
            for role,name,verify,value in plan:
                entry=dict(action=name,posted=False,verified=False)
                row["attempts"].append(entry)
                with ExitStack() as stack:
                    t0=clock()
                    if engine=="dp":
                        follow=reuse and worker is not None and key=="calc" and os.environ.get("BENCH_RECEIPTS")=="1"
                        if reuse and worker:
                            p=worker
                            if not follow:
                                assert call(p,op="handoff")["released"]
                        else:
                            p=proc(ctx if reuse else stack,[DP,"--local","native-pool","--write","session"],env)
                            worker=p
                        if not follow:
                            r=call(p,op="route",pid=w["pid"],xid=w["xid"],title=w["title"])
                        if r["pid"]!=w["pid"] or r["xid"]!=w["xid"]:raise RuntimeError("identity")
                    else:
                        if reuse and worker:
                            p=worker
                        else:
                            p=proc(ctx if reuse else stack,[FF,str(w["pid"]),"write"])
                            if recv(p)!="READY": raise RuntimeError("startup")
                            worker=p
                    t1=clock()
                    text=role=="AXTextArea"
                    try:
                        if engine=="dp":
                            reply=call(p,op="perform_named",name=name,action="set_text" if text else "invoke",
                                       **({"value":value} if text else {"after_label":"\u200e"+previous} if follow else {}))
                            if follow:entry["after"]=previous
                            entry["via"]=reply.get("via","text")
                        else:
                            reply=send(p,[role,name]+([value] if text else []))
                            if reply!="OK":raise RuntimeError(reply)
                        entry["posted"]=True
                    except RuntimeError as err:
                        entry["error"]=str(err)
                    until=clock()+.6
                    while True:
                        if send(checker,[verify,value])=="YES":
                            entry["verified"]=True
                            break
                        if clock()>=until:break
                        time.sleep(.012)
                    t2=clock()
                    previous=value
                    if key=="calc" and name.isdigit() and entry["verified"]:
                        row["digit"]=send(checker,["display","read_test_digit"])
                        if row["digit"]!=value:raise RuntimeError("source_changed")
                    entry.update(active_ms=round((t2-t1)*1000,2),total_ms=round((t2-t0)*1000,2))
                    if not entry["verified"] or not entry["posted"]:
                        raise RuntimeError(entry.get("error","no_receipt"))
            if key=="text":
                if sp.check_output(["./save",file,plan[0][-1]],timeout=5).strip()!=b"saved":
                    raise RuntimeError("save_failed")
                if Path(file).read_text()!=plan[0][-1]:raise RuntimeError("disk_mismatch")
                row["persisted"]=True
            row["passed"]=True
            for k in ("total_ms","active_ms"):row[k]=round(sum(x[k] for x in row["attempts"]),2)
    except Exception as e:
        row["error"]=str(e)[:95]
    row["wall_ms"]=round((clock()-start)*1000,2)

    return row
if __name__=="__main__":
    tag=sys.argv[1]
    if not tag.isalnum() or not __debug__: sys.exit("invalid test invocation")
    paths=[DP,str(Path(DP).with_name("libpilot_host.dylib")),FF,"./check","./save",__file__]
    Path(tag+".sha").write_text(json.dumps({Path(p).name:hashlib.sha256(Path(p).read_bytes()).hexdigest() for p in paths}))
    def emit(row):
        print(json.dumps(row,ensure_ascii=False),flush=True)
    if sys.argv[3:] in (["chain"],["transfer"]):
        if sys.argv[3:]==["transfer"]:os.environ["BENCH_TRANSFER"]="1"
        for i in range(int(sys.argv[2])):
            for engine in (["dp","ff"] if i%2==0 else ["ff","dp"]):
                for key in (("calc","text") if sys.argv[3:]==["transfer"] else ("calc","code","pdf","text")):
                    r=run(key,engine,i,tag,digit if key=="text" else None)
                    emit(r)
                    if not r["passed"]:sys.exit("incomplete chain; inspect before continuing")
                    if key=="calc":digit=r["digit"]
        sys.exit(0)
    for i in range(int(sys.argv[2])):
        for j,key in enumerate(sys.argv[3:]):
            for engine in (["dp","ff"] if (i+j)%2==0 else ["ff","dp"]):
                r=run(key,engine,i,tag)
                emit(r)
                if not r["passed"] and any(e["verified"] for e in r["attempts"]):
                    sys.exit("partial; check app before continuing")
