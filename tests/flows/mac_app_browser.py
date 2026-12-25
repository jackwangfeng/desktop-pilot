"""Isolated Chrome form, using only data produced by mac_apps.py."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer as HTTPServer
from threading import Thread
from tempfile import TemporaryDirectory
import secrets
from mac_apps import DP,ENV,sp,Path,json,sys,clock,time,ExitStack,proc,recv,send,hashlib

CHROME="/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
FF="web/app/.build/release/freefall-client"

class Page(BaseHTTPRequestHandler):
    def log_message(self,*args): pass
    def respond(self,body):
        self.send_response(200)
        self.send_header('Content-Type','text/html; charset=utf-8')
        self.send_header('Cache-Control','no-store')
        self.end_headers()
        self.wfile.write(body.encode())
    def do_GET(self):
        if self.path == self.server.path+"/state":
            return self.respond(self.server.state)
        if self.path!=self.server.path:return self.send_error(404)
        self.respond("""<!doctype html><meta charset=utf-8><title>DPBench103 Ticket RUNID</title>
        <h1>Dispatch desk</h1><p>Transfer</p>
        <form style="font:18px sans-serif;margin:40px"><label>Ticket<input aria-label="Ticket"></label>
        <p><label>Team<input aria-label="Team"></label></p>
        <p><label>Note<input aria-label="Note"></label></p>
        <button>Confirm</button></form><output></output>
        <script>setInterval(async()=>{if(await(await fetch(location.pathname+"/state")).text()=="stop")window.close()},150);
        document.forms[0].onsubmit=e=>{e.preventDefault();
        let data=Array.from(document.querySelectorAll("input"),x=>x.value);
        fetch(location.href,{method:"POST",body:JSON.stringify(data)});
        document.querySelector("output").textContent="Recorded"}</script>""".replace("RUNID",self.server.path[1:]))
    def do_POST(self):
        if self.path!=self.server.path:return self.send_error(404)
        data=json.loads(self.rfile.read(min(1024,int(self.headers["Content-Length"]))))
        self.server.receipts.append((clock(),data))
        self.respond("ok")

def trial(server,i,engine,tag):
    source=Path(f"DPBench103-chainA-{i}-{engine}.txt").read_text()
    assert source=="BenchOrion"+str(i+1)
    values=[source,"BenchTeam"+str(i),"Bench测试"+str(i) if i%2 else "BenchNote"+str(i)]
    row=dict(i=i,engine=engine,passed=False,steps=0)
    server.path="/"+secrets.token_hex(12)
    server.receipts=[]
    server.state="active"
    with TemporaryDirectory(dir=".",prefix="ChromeLab") as profile:
        url=f"http://127.0.0.1:{server.server_port}"+server.path
        p=None
        marker="DPBench103 Ticket "+server.path[1:]
        if "--main" in sys.argv:
            sp.run(["open","-b","com.google.Chrome",url],check=True)
        else:
            p=sp.Popen([CHROME,"--user-data-dir="+str(Path(profile).resolve()),"--no-first-run",
                    "--no-default-browser-check","--disable-background-networking",
                    "--force-renderer-accessibility","--app="+url],stdout=sp.DEVNULL,stderr=sp.DEVNULL)
        try:
            for _ in range(30):
                time.sleep(.2)
                wins=json.loads(sp.check_output([DP,"--local","list_windows"],timeout=4))["windows"]
                match=[w for w in wins if (not p or w["pid"]==p.pid) and marker in w["title"]]
                if len(match)==1:break
            w,=match
            time.sleep(.5)
            names=["Ticket","Team","Note"]
            task=dict(anchor="Transfer",receipt="Recorded",steps=[dict(op="set_text",name=n,value=v)
                for n,v in zip(names,values)]+[dict(op="invoke",name="Confirm")])
            with ExitStack() as ctx:
                before=clock()
                if engine=="dp":
                    done=sp.run([DP,"--local","web",str(w["xid"]),"--write","script"],
                                input=json.dumps(task),text=True,capture_output=True,timeout=10,env=ENV)
                    result=json.loads(done.stdout)
                    row["steps"]=result.get("completed",0)
                    if not result.get("ok"):raise RuntimeError(result.get("error","unknown"))
                    row["steps"]=4
                else:
                    worker=proc(ctx,[FF,str(w["pid"]),"focus" if "--focus" in sys.argv else "write"])
                    if recv(worker)!="READY":raise RuntimeError("open")
                    for cmd in [["AXTextField",n,v] for n,v in zip(names,values)]+[["AXButton","Confirm"]]:
                        answer=send(worker,cmd)
                        if answer!="OK": raise RuntimeError(answer)
                        row["steps"]+=1
                        if "--settle" in sys.argv and cmd[0]=="AXTextField":
                            time.sleep(.1)
                end=clock()+1
                while not server.receipts and clock()<end:time.sleep(.01)
                time.sleep(.1)
                if len(server.receipts)!=1 or server.receipts[0][1]!=values:
                    raise RuntimeError("wrong_receipt")
                row.update(passed=True,ms=round((server.receipts[0][0]-before)*1000,2))
        except Exception as exc:
            row["error"]=type(exc).__name__+":"+str(exc)[:72]
        finally:
            if not p:
                server.state="stop"
                for _ in range(10):
                    time.sleep(.15)
                    wins=json.loads(sp.check_output([DP,"--local","list_windows"],timeout=4))["windows"]
                    if not any(marker in w["title"] for w in wins):break
                else: raise RuntimeError("test tab still open")
            elif p.poll() is None:
                p.terminate()
                p.wait(timeout=8)
            if len(server.receipts)==1:
                row["field_check"]=[("correct" if v==expected else "empty" if not v else
                    "swapped" if v in values else "other") for v,expected in zip(server.receipts[0][1],values)]
            row["submits"]=len(server.receipts)
            row["verified"]=len(server.receipts)==1 and server.receipts[0][1]==values
            row["passed"] &= row["verified"]
    print(json.dumps(row),flush=True)
if __name__=="__main__":
    assert __debug__
    tag=sys.argv[1]
    assert tag.isalnum()
    paths=[DP,str(Path(DP).with_name("libpilot_host.dylib")),FF,__file__]
    Path(tag+".sha").write_text(json.dumps({Path(p).name:hashlib.sha256(Path(p).read_bytes()).hexdigest() for p in paths}))
    with HTTPServer(("127.0.0.1",0),Page) as server:
        Thread(target=server.serve_forever,daemon=True).start()
        for i in range(int(sys.argv[2])):
            for engine in (["ff","dp"] if i%2 else ["dp","ff"]):
                trial(server,i,engine,tag)
        server.shutdown()
