"""Receipt checks on a dedicated, zeroed Calculator in the Mac test account."""
from mac_apps import DP, activate, call, send, proc, recv, ExitStack, time
import json

def test():
    if not __debug__:
        raise ValueError("assertions required")
    w=activate("calc",None)
    with ExitStack() as ctx:
        check=proc(ctx,["./check106",str(w["pid"]),w["title"]])
        assert recv(check)=="READY"
        def verify(value):
            assert send(check,["display",value])=="YES"
        def start():
            p=proc(ctx,[DP,"--local","native-pool","--write","session"])
            call(p,op="route",pid=w["pid"],xid=w["xid"],title=w["title"])
            return p
        def reject(p,label,value):
            reply=json.loads(send(p,dict(op="perform_named",action="invoke",name="2",after_label=label)))
            assert reply.get("error")=="receipt_mismatch",reply
            time.sleep(.06)
            verify(value)
            assert json.loads(send(p,dict(op="perform_named",action="invoke",name="2")))["error"]=="native_route_required"
        verify("0")
        reject(start(),"\u200e0","0")
        print("no_previous_action verified")
        for mode in ("unchanged","wrong","expired","reused"):
            verify("0")
            p=start()
            value="0" if mode=="unchanged" else "1"
            call(p,op="perform_named",action="invoke",name=value)
            verify(value)
            if mode=="expired":time.sleep(2.1)
            if mode=="reused":
                call(p,op="perform_named",action="invoke",name="2",after_label="\u200e1")
                value="12"
                verify(value)
            reject(p,"\u200e"+dict(wrong="7",unchanged="0",expired="1",reused="1")[mode],value)
            while value!="0":
                call(start(),op="perform_named",action="invoke",name="删除")
                value=value[:-1] or "0"
                verify(value)
            print(mode,"verified")
if __name__=="__main__":test()
