"""Exercise the installed-style launcher against a private, offline CLI fixture."""
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SKILL = ROOT / "skills" / "desktop-pilot"
DP = SKILL / "scripts" / "dp.py"
PIN = "a" * 64
ADDRESS = "192.168.0.12:21118"
MOCK = r'''#!/usr/bin/env python3
import json
import sys
import base64
import os
if sys.argv[1:] == ["--help"]:
    print("--via SSH_ALIAS --fingerprint --password-stdin --desktop Desktop guide: Desktop keepalive:")
    sys.exit()
if "--capabilities" in sys.argv:
    print("{}")
    sys.exit()
assert sys.argv[1:] in [
    ["--password-stdin","--desktop","session"],
    ["--via","jump","--password-stdin","--desktop","--write","session"],
]
login = json.loads(input())
assert login["address"]=="192.168.0.12:21118" and login["fingerprint"]=="a"*64
assert login["password"]=="fixture-only"
case = os.getenv("GUIDE_TEST")
for i,line in enumerate(sys.stdin):
    cmd=json.loads(line)
    image = base64.b64encode(b"\x89PNG\r\n\x1a\n").decode()
    if cmd["op"]=="handoff":
        print(json.dumps(dict(ok=True, disconnected=True)),flush=True)
        break
    if case:
        result = dict(ok=True, writable="--write" in sys.argv, view=f"view{i}", width=1,
                      height=1, png_base64=image)
        if case=="runtime" and cmd["op"]!="look":
            op=cmd["op"]
            if op=="queue_start":
                assert cmd["view"]=="view0"
                queue="abcd000000000000"
                status="open"
                result=dict(ok=True,queue=queue)
            elif op in ("subscribe","unsubscribe"):
                result=dict(ok=True)
            elif op=="sample":
                result=dict(ok=True,ready=True,state=dict(scheduler=dict(queue=queue,status=status)),png_base64=image)
            else:
                assert op in ("queue_finish","queue_cancel","queue_push","runtime_state")
                if op!="runtime_state":
                    assert cmd["queue"]==queue
                if op=="queue_push":
                    assert cmd["index"]==0 and "step" not in cmd
                if op=="queue_finish":status="complete"
                if op=="queue_cancel":status="stopped"
                result=dict(ok=True,state=dict(scheduler=dict(queue=queue,status=status)))
            print(json.dumps(result),flush=True)
            continue
        if case=="detail":
            if i==0:
                assert cmd==dict(op="look")
            elif i==1:
                assert cmd==dict(op="look",region=[0,0,1,1])
                result.update(image_region=cmd["region"])
            else:
                assert i==2 and cmd==dict(op="act",view="view1",action="invoke",id="c0",expect="Done")
                result.update(dispatched=True,verified=True)
            print(json.dumps(result),flush=True)
            continue
        if case=="flow":
            if i==0:
                assert cmd==dict(op="look")
            else:
                assert i==1 and cmd==dict(op="flow",view="view0",steps=[dict(action="invoke",id="c1")],expect="Done")
                result.update(dispatched=True,completed=1,verified=True)
            print(json.dumps(result),flush=True)
            continue
        if case=="pages":
            if i == 1:
                assert cmd == dict(op="look", more=True)
            else:
                assert cmd == dict(op="look")
            result.update(controls_partial=True, controls_more=i==0)
            print(json.dumps(result),flush=True)
            continue
        if case=="controls":
            if i==0:
                assert cmd=={"op":"look"}
                result.update(mode="controls",controls=[dict(id="c2",role="push-button",name="Go",enabled=True,actions=["invoke"])])
            elif i==1:
                assert cmd==dict(op="act",view="view0",action="invoke",id="c2")
                result.update(mode="controls",dispatched=True,controls=[dict(id="c7",role="text",name="Code",enabled=True,actions=["set_text"])])
            elif i==2:
                assert cmd==dict(op="act",view="view1",action="set_text",id="c7",value="AB 27")
                result.update(mode="visual",dispatched=True)
            else:
                raise AssertionError("unexpected action")
            print(json.dumps(result),flush=True)
            continue
        if case=="borrow" and cmd["op"]=="run_goal":
            assert cmd==dict(op="run_goal",goal="check example")
            print(json.dumps(dict(ok=True,verified=True,actions=[],status="verified")),flush=True)
            continue
        if case=="borrow" and cmd["op"]=="guide_task":
            assert cmd["profile"]["hybrid"]["browser"]
            assert cmd["args"]["goal"]=="check example"
            print(json.dumps(dict(ok=True,verified=True,receipt="Test completed")),flush=True)
            continue
        if case=="page":
            if i == 2:
                assert cmd==dict(op="page_state",region=[0,0,1,1])
                result.update(page_state="unknown",page_region=cmd["region"])
            else:
                assert cmd=={"op":"look" if i==0 else "page_state"}
            result.update(foreground_app="browser",browser_region=[0,0,1,1])
            if i==1:
                result.update(page_state="human_verification",page_next="Pause for user verification.")
            print(json.dumps(result),flush=True)
            continue
        if case=="field":
            result.update(foreground_app="browser",browser_fill=True)
            if i==1:
                assert cmd==dict(op="fill_field",label="Field",value="Example",view="view0")
                result.update(verified=True,dispatched=True)
            elif i==2:
                assert cmd["op"]=="fill_field" and cmd["view"]=="view1"
                result.update(ok=False,error="field_not_empty",verified=False,dispatched=False)
            print(json.dumps(result),flush=True)
            continue
        if case=="literal":
            result.update(apps=["powershell","notepad","explorer"],paste_text=True,
                          foreground_app="notepad" if i else "powershell")
            if cmd["op"]=="act":
                if cmd["action"]=="paste_text":
                    assert cmd["text"]=="first\n第二行"
                else:
                    assert cmd["action"]=="type_and_enter"
                    assert cmd["text"]==r'Write-Output "C:\temp\logs"'
                with open("writes","a") as f:
                    f.write("1")
                result.update(dispatched=True)
            print(json.dumps(result),flush=True)
            continue
        if case=="mac":
            result.update(apps=["terminal","textedit","finder","safari","calculator"],platform="macos")
            if i==1:
                assert cmd=={"op":"act","view":"view0","action":"hotkey","key":"n"}
                result.update(dispatched=True)
            print(json.dumps(result),flush=True)
            continue
        if case=="apps":
            result.update(apps=["powershell","notepad","explorer"],foreground_app="other")
            if i==0:
                assert cmd=={"op":"look"}
            if i==1:
                assert cmd=={"op":"act","view":"view0","action":"open_app","app":"powershell"}
                result.update(ok=False,dispatched=True,window_matched=False,error="window_not_confirmed",next="Do not relaunch.")
            if i==2:
                assert cmd=={"op":"wait_window","app":"powershell"}
                result.update(window_matched=True,foreground_app="powershell")
            print(json.dumps(result),flush=True)
            continue
        if case=="occupied" and i==0:
            result.update(writable=False,control_status="other_viewer",control_hint="Earlier viewer holds control. Refresh with look.")
        if cmd["op"]=="act":
            assert cmd=={"op":"act","action":"click","view":f"view{i-1}","x":0,"y":0}
            if case in ("changed","revoked","reconnect"):
                result.update(ok=False, dispatched=False, writable=case!="revoked",
                              error="reconnected" if case=="reconnect" else "screen_changed")
            else:
                with open("writes","a") as f:
                    f.write("1")
                if case=="lost":
                    sys.exit()
                result.update(dispatched=True)
                if case=="after_disconnect":
                    result = dict(dispatched=True, ok=False, error="connection_lost")
        else:
            assert cmd=={"op":"look"}
        print(json.dumps(result),flush=True)
    elif cmd["op"]=="screenshot":
        print(json.dumps(dict(ok=True,writable="--write" in sys.argv,frame=str(i),width=1,height=1,
                              png_base64=image)),flush=True)
    else:
        assert cmd=={"op":"click","frame":"0","x":0,"y":0}
        print('{"ok":true,"dispatched":true}',flush=True)
'''


@unittest.skipUnless(os.name == "posix", "fixture uses Unix script executables")
class DesktopSkill(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.work = Path(folder.name)
        for name in ("cli", "mcp", "agent", "resident"):
            path = self.work / ("pilot-" + name)
            path.write_text(MOCK, encoding="utf-8")
            path.chmod(0o700)
        self.env = dict(os.environ, DESKTOP_PILOT_BIN=folder.name, CODEX_THREAD_ID=folder.name)
        self.cmd = [sys.executable, str(DP), "desktop", ADDRESS, "--pin", PIN]

    def test_session_login_picture_action_cleanup(self):
        with subprocess.Popen(
            self.cmd + ["--via", "jump", "--write"],
            env=self.env, cwd=self.work, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        ) as proc:
            try:
                proc.stdin.write(b"fixture-only\n")
                proc.stdin.flush()
                line = proc.stdout.readline()
                self.assertNotIn(b"fixture-only", line)
                self.assertNotIn(b"png_base64", line)
                first = json.loads(line)
                self.assertTrue(first["writable"])
                path = Path(first["image_path"])
                self.assertEqual(path.stat().st_mode & 0o077, 0)
                self.assertTrue(path.read_bytes().startswith(b"\x89PNG"))
                proc.stdin.write(b'{"op":"click","frame":"0","x":0,"y":0}\n')
                proc.stdin.flush()
                action = json.loads(proc.stdout.readline())
                self.assertTrue(action["dispatched"])
                self.assertEqual(action["next"], "screenshot")
                self.assertFalse(path.exists())
                proc.stdin.write(b'{"op":"screenshot"}\n')
                proc.stdin.flush()
                new = Path(json.loads(proc.stdout.readline())["image_path"])
                self.assertTrue(new.exists())
                out, err = proc.communicate(b"quit\n", timeout=5)
                self.assertEqual((proc.returncode, out, err), (0, b"", b""))
                self.assertFalse(new.parent.exists())
            finally:
                if proc.poll() is None:
                    proc.kill()

    def guided(self, case, write=True):
        args = self.cmd + ["--guide"] + (["--write", "--via", "jump"] if write else [])
        proc = subprocess.Popen(args, env=dict(self.env, GUIDE_TEST=case), cwd=self.work,
                                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.addCleanup(proc.__exit__, None, None, None)
        self.addCleanup(lambda: proc.kill() if proc.poll() is None else None)

        def send(line):
            proc.stdin.write(line.encode() + b"\n")
            proc.stdin.flush()
            return json.loads(proc.stdout.readline())

        first = send("fixture-only")
        self.assertNotIn("frame", first)
        self.assertTrue(Path(first["image_path"]).is_file())
        return proc, first, send

    def assert_disconnected(self, proc):
        out, err = proc.communicate(b"quit\n", timeout=5)
        self.assertTrue(json.loads(out)["disconnected"])
        self.assertEqual((proc.returncode, err), (0, b""))

    def test_guide_prefers_controls_then_returns_to_visual(self):
        proc, first, send = self.guided("controls")
        self.assertIn("Use controls first",first["next"])
        self.assertIn('view0 invoke ID',first["next"])
        bad = send("view0 set_text c2 no")
        self.assertEqual(bad["error"], "invalid_control")
        self.assertEqual(bad["failure"]["reason"], "action_unavailable")
        self.assertEqual(bad["failure"]["execution"], "not_sent")
        self.assertNotIn("failure", send("help"))
        edit=send('["view0 invoke c2"]')
        self.assertTrue(edit["dispatched"])
        self.assertEqual(send("view1 invoke c2")["failure"]["reason"], "control_not_in_view")
        visual=send('["view1 set_text c7 AB 27"]')
        self.assertEqual(visual["mode"], "visual")
        self.assertIn("Inspect image_path",visual["next"])
        self.assertNotIn("controls",visual)
        self.assert_disconnected(proc)

    def test_mac_guide_only_offers_supported_shortcuts(self):
        proc, first, send = self.guided("mac")
        self.assertIn("view0 open_app terminal", first["next"])
        self.assertNotIn("powershell", first["next"])
        self.assertNotIn("view0 win_r", send("help")["commands"])
        self.assertEqual(send("view0 win_r")["error"], "unsupported_input")
        self.assertEqual(send("view0 open_app powershell")["error"], "invalid_app")
        self.assertTrue(send("view0 hotkey n")["dispatched"])
        self.assert_disconnected(proc)

    def test_guide_open_and_wait_without_relaunch(self):
        proc, first, send = self.guided("apps")
        self.assertIn("view0 open_app powershell", first["next"])
        self.assertIn("commands", send("view0 help"))
        self.assertEqual(send("view0 open_app powershell extra")["error"], "invalid_app")
        launched = send("view0 open_app PowerShell")
        self.assertTrue(launched["dispatched"])
        self.assertFalse(launched["window_matched"])
        self.assertIn("Do not relaunch", launched["next"])
        self.assertTrue(send("wait_window powershell")["window_matched"])
        self.assert_disconnected(proc)

    def test_guide_shows_occupancy_and_recovers_in_place(self):
        proc, first, send = self.guided("occupied")
        self.assertFalse(first["writable"])
        self.assertIn("Earlier viewer", first["next"])
        denied = send(first["view"] + " click 0 0")
        self.assertEqual(denied["control_status"], "other_viewer")
        self.assertIn("look", denied["next"])
        self.assertTrue(send("look")["writable"])
        self.assert_disconnected(proc)
        self.assertFalse((self.work / "writes").exists())

    def test_guide_refreshes_and_rejects_stale_view(self):
        proc, first, send = self.guided("stable")
        old = first["view"] + " click 0 0"
        self.assertIn(first["view"], first["next"])
        self.assertIn("commands", send("help"))
        self.assertEqual(send(first["view"] + " unknown")["error"], "invalid_command")
        new = send(old)
        self.assertTrue(new["dispatched"])
        self.assertNotEqual(new["view"], first["view"])
        self.assertFalse(Path(first["image_path"]).exists())
        self.assertEqual(send(old)["error"], "view_mismatch")
        self.assertTrue(send("look")["ok"])
        self.assertEqual((self.work / "writes").read_text(), "1")
        self.assert_disconnected(proc)

    def test_guide_blocks_changed_screen_reconnect_and_read_only(self):
        for case, error in [("changed", "screen_changed"), ("revoked", "screen_changed"),
                            ("reconnect", "reconnected"), ("readonly", "read_only")]:
            with self.subTest(case=case):
                proc, first, send = self.guided(case, case != "readonly")
                r = send(first["view"] + " click 0 0")
                self.assertEqual(r["error"], error)
                self.assertFalse(r["dispatched"])
                self.assertTrue(Path(r["image_path"]).is_file())
                self.assert_disconnected(proc)
                self.assertFalse((self.work / "writes").exists())

    def test_guide_does_not_replay_after_disconnect(self):
        for case in ["lost", "after_disconnect"]:
            with self.subTest(case=case):
                proc, first, send = self.guided(case)
                r = send(first["view"] + " click 0 0")
                self.assertFalse(r["ok"])
                self.assertTrue(r["outcome_unknown" if case == "lost" else "dispatched"])
                self.assertEqual(proc.wait(timeout=5), 1)
                self.assertEqual((self.work / "writes").read_text(), "1")
                (self.work / "writes").unlink()

    @unittest.skipUnless(os.name == "posix", "POSIX pipe")
    def test_pipe_warns_without_dispatching_partial_command(self):
        import select
        proc, first, _ = self.guided("mac")
        proc.stdin.write(b"view0 hotkey n")
        proc.stdin.flush()
        self.assertTrue(select.select([proc.stdout], [], [], 3)[0])
        warning = json.loads(proc.stdout.readline())
        self.assertEqual(warning["error"], "missing_newline")
        self.assertFalse(warning["dispatched"])
        proc.stdin.write(b"\n")
        proc.stdin.flush()
        self.assertTrue(json.loads(proc.stdout.readline())["dispatched"])
        self.assert_disconnected(proc)

    def test_framed_commands_need_no_newline_and_cannot_batch(self):
        import select
        proc, first, _ = self.guided("mac")
        self.assertIn('["look"]', first["next"])
        for invalid in [b'["look","quit"]', b'["look\\nquit"]', b'["look"][]']:
            proc.stdin.write(invalid + b"\n")
            proc.stdin.flush()
            self.assertFalse(json.loads(proc.stdout.readline())["dispatched"])
        proc.stdin.write(b'["view0 hotkey n"]')
        proc.stdin.flush()
        self.assertTrue(select.select([proc.stdout], [], [], 3)[0])
        self.assertTrue(json.loads(proc.stdout.readline())["dispatched"])
        out, err = proc.communicate(b'\n["quit"]', timeout=5)
        self.assertTrue(json.loads(out)["disconnected"])
        self.assertEqual((proc.returncode, err), (0, b""))

    def manager(self, *args, data=b"", code=0, env=None):
        proc = subprocess.run([sys.executable, str(DP), "session", *args], input=data,
                              capture_output=True, timeout=5, env=env or self.env)
        self.assertEqual(proc.returncode, code, proc.stderr)
        return json.loads(proc.stdout)

    def test_bad_escape_is_discarded_without_newline(self):
        import select
        proc, _, _ = self.guided("literal")
        for frame in (br'["view0 type_and_enter C:\tmp\logs"]', br'["view0 type C:\temp"]', b'["look","quit"]', b'["look"][]'):
            proc.stdin.write(frame)
            proc.stdin.flush()
            self.assertTrue(select.select([proc.stdout], [], [], 2)[0])
            reply = json.loads(proc.stdout.readline())
            self.assertEqual(reply["execution"], "not_sent")
            self.assertFalse(reply["dispatched"])
            if b"C:" in frame:
                self.assertEqual(reply["error"], "invalid_escape")
                self.assertEqual(frame[reply["column"]-1], 92)
                self.assertNotIn("logs", str(reply))
        proc.stdin.write(b'["look"]')
        proc.stdin.flush()
        self.assertEqual(json.loads(proc.stdout.readline())["view"], "view1")
        self.assertFalse((self.work/"writes").exists())
        self.assert_disconnected(proc)

    def test_background_and_planner_share_one_connection(self):
        self.env["GUIDE_TEST"]="borrow"
        login=self.work/"login"
        login.write_text(json.dumps(dict(address=ADDRESS,fingerprint=PIN,password="fixture-only")))
        login.chmod(0o600)
        opened=self.manager("start","--login-file",str(login),"--via","jump","--write")
        self.assertTrue(opened["background"])
        try:
            name=opened["dp_session"]
            delegated=self.manager("goal",data=b"check example\n")
            self.assertTrue(delegated["verified"])
            self.assertTrue(delegated["reused"])
            self.assertEqual(delegated["dp_session"],name)
            self.assertEqual(self.manager("status",code=1)["error"],"refresh_required")
            for target in (["--session",name],["--login-file",str(login),"--via","jump"]):
                result=subprocess.run([sys.executable,str(DP.with_name("desktop_task.py")),*target,
                    "--write","--auto","--region","0","0","1","1","--expect-screen","Test completed",
                    "--request-id","borrow-test-01"],input=b"check example",capture_output=True,
                    env=self.env,timeout=6)
                self.assertEqual(result.returncode,0,(result.stderr,result.stdout))
                report=json.loads(result.stdout)
                self.assertTrue(report["verified"] and report["reused"])
                self.assertEqual(report["dp_session"],name)
                self.assertTrue(self.manager("look")["writable"])
            self.assertEqual(len(self.manager("list")["sessions"]),1)
        finally:
            self.assertTrue(self.manager("quit")["disconnected"])

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux pipe detection")
    def test_password_only_pipe_keeps_session(self):
        self.env["GUIDE_TEST"]="borrow"
        result=subprocess.run(self.cmd+["--guide","--via","jump","--write"],
                              input=b"fixture-only\n",env=self.env,capture_output=True,timeout=6)
        self.assertTrue(json.loads(result.stdout)["background"])
        try:
            self.assertTrue(self.manager("look")["ok"])
        finally:
            self.assertTrue(self.manager("quit")["disconnected"])

    def test_session_can_recover_from_pending_plain_input(self):
        import select
        proc, _, _ = self.guided("mac")
        proc.stdin.write(b"view0 hotkey n")
        proc.stdin.flush()
        self.assertTrue(select.select([proc.stdout], [], [], 3)[0])
        self.assertEqual(json.loads(proc.stdout.readline())["error"], "missing_newline")
        self.assertEqual(self.manager("look",code=1)["error"],"pending_input_discarded")
        self.assertEqual(self.manager("status")["view"],"view0")
        self.assertTrue(self.manager("quit")["disconnected"])
        self.assertEqual(proc.wait(timeout=5),0)

    def test_external_host_scope(self):
        import uuid
        self.env.pop("CODEX_THREAD_ID", None)
        session = str(uuid.uuid4())
        self.env["DESKTOP_PILOT_SESSION_ID"] = session
        proc, first, _ = self.guided("literal")
        self.assertEqual(self.manager("list")["sessions"][0]["dp_session"], first["dp_session"])
        for other in (dict(self.env, DESKTOP_PILOT_SESSION_ID=str(uuid.uuid4())),
                      dict(self.env, CODEX_THREAD_ID=session)):
            self.assertEqual(self.manager("list", env=other)["sessions"], [])
        self.assertTrue(self.manager("quit")["disconnected"])
        self.assertEqual(proc.wait(timeout=5), 0)

    def test_reuse_lifecycle_and_thread_scope(self):
        proc, first, _ = self.guided("literal")
        name = first["dp_session"]
        self.assertEqual(self.manager("list")["sessions"][0]["dp_session"], name)
        other = dict(self.env, CODEX_THREAD_ID=self.env["CODEX_THREAD_ID"]+"-other")
        self.assertEqual(self.manager("list", env=other)["sessions"], [])
        duplicate = subprocess.run(self.cmd+["--guide","--write","--via","jump"], env=self.env,
                                   input=b"", capture_output=True, timeout=5, check=True)
        self.assertTrue(json.loads(duplicate.stdout)["reused"])
        self.assertEqual(self.manager("status", "--id", name)["view"], "view1")
        self.assertEqual(self.manager("look")["view"], "view2")
        self.assertTrue(self.manager("quit")["disconnected"])
        self.assertEqual(proc.wait(timeout=5), 0)
        self.assertEqual(self.manager("list")["sessions"], [])

    def test_session_send_matches_guide_syntax_without_replay(self):
        proc, _, _ = self.guided("normal")
        first = self.manager("send", data=b'["view0 click 0 0"]\n')
        self.assertTrue(first["dispatched"])
        stale = self.manager("send", data=b'["view0 click 0 0"]', code=1)
        self.assertEqual(stale["error"], "view_mismatch")
        for invalid in (b'[view1 click 0 0]', b'["look","quit"]', b'["look"]["quit"]',
                        br'["view1 type C:\bad\path"]', b'["view1 click 0 0"]\nquit'):
            reply = self.manager("send", data=invalid, code=1)
            self.assertIn(reply["error"], ("invalid_escape", "invalid_json", "invalid_command_frame"))
            self.assertFalse(reply["dispatched"])
            self.assertEqual(reply["execution"], "not_sent")
        self.assertTrue(self.manager("send", data=b"view1 click 0 0\n")["dispatched"])
        self.assertEqual(self.manager("send", data=b'["look"]')["view"], "view3")
        self.assertEqual((self.work/"writes").read_text(), "11")
        self.assert_disconnected(proc)

    def run_drive(self,proposal,code):
        self.guided("runtime")
        config={"view":"view0","streams":["state","keyframes"],"steps":[{"action":"set_text","id":"c0","value":"private-example"}]}
        result=subprocess.run([sys.executable,str(DP),"session","drive"],env=self.env,
            input=json.dumps(config).encode()+b"\n"+proposal,capture_output=True,timeout=5)
        self.assertEqual(result.returncode,code,result.stderr)
        self.assertNotIn(b"private-example",result.stdout)
        self.assertEqual(self.manager("runtime_state")["state"]["scheduler"]["status"],"stopped" if code else "complete")
        self.manager("quit")
        return [json.loads(line) for line in result.stdout.splitlines()]

    def test_drive_stream_to_image_and_receipt(self):
        rows=self.run_drive(b'{"select":0}\n{"finish":true}\n',0)
        self.assertIn("png_base64",rows[-1])
        self.assertEqual(rows[-1]["state"]["scheduler"]["status"],"complete")

    def test_drive_rejects_provider_injected_step(self):
        rows=self.run_drive(b'{"select":0,"value":"override"}\n',1)
        self.assertEqual(rows[-1]["error"],"drive_interrupted")

    def test_drive_truncation_cancels(self):
        self.run_drive(b'{"select":',1)

    def test_session_flow_preserves_view_and_refuses_replay(self):
        proc, _, _ = self.guided("flow")
        data=b'{"view":"view0","steps":[{"action":"invoke","id":"c1"}],"expect":"Done"}'
        result=self.manager("flow",data=data)
        self.assertEqual(result["completed"],1)
        self.assertTrue(result["verified"])
        self.assertEqual(self.manager("flow",data=data,code=1)["error"],"view_mismatch")
        self.assert_disconnected(proc)

    def test_detail_and_single_action_receipt(self):
        proc, _, _ = self.guided("detail")
        detail = self.manager("look", "--region", "0", "0", "1", "1")
        self.assertEqual(detail["image_region"], [0,0,1,1])
        data = b'{"view":"view1","action":"invoke","id":"c0","expect":"Done"}'
        self.assertTrue(self.manager("act", data=data)["verified"])
        stale = self.manager("act", data=data, code=1)
        self.assertEqual(stale["error"], "view_mismatch")
        self.assertEqual(stale["failure"]["inspect"], "look")
        self.assertFalse(stale["failure"]["retryable"])
        self.assert_disconnected(proc)

    def test_control_pages_keep_session(self):
        proc, _, _ = self.guided("pages")
        result = self.manager("look", "--more")
        self.assertEqual(result["view"], "view1")
        self.assertFalse(result["controls_more"])
        self.assertEqual(self.manager("look", "--more", code=1)["error"], "no_more_controls")
        self.assertEqual(self.manager("look")["view"], "view2")
        self.assert_disconnected(proc)

    def test_browser_page_is_observation(self):
        proc, _, _ = self.guided("page")
        result = self.manager("page")
        self.assertEqual(result["execution"], "observed")
        self.assertEqual(result["page_state"], "human_verification")
        self.assertEqual(result["next"], "Pause for user verification.")
        scoped = self.manager("page", "--region", "0", "0", "1", "1")
        self.assertEqual(scoped["page_region"], [0,0,1,1])
        self.assertEqual(scoped["page_state"], "unknown")
        self.assert_disconnected(proc)

    def test_browser_fill_verified_without_echo_or_replay(self):
        proc, _, _ = self.guided("field")
        result=self.manager("fill","Field",data=b"Example\n")
        self.assertTrue(result["verified"])
        self.assertEqual(result["execution"],"verified")
        self.assertNotIn("Example", json.dumps(result))
        refusal=self.manager("fill","Field",data=b"Different",code=1)
        self.assertFalse(refusal["verified"])
        self.assertFalse(refusal["dispatched"])
        self.assertEqual(refusal["error"],"field_not_empty")
        self.assert_disconnected(proc)

    def test_literal_paths_multiline_and_no_replay(self):
        proc, first, _ = self.guided("literal")
        data = br'Write-Output "C:\temp\logs"'+b"\n"
        block = "first\n第二行\n".encode()
        self.assertEqual(self.manager("paste","view0", data=block, code=1)["error"],"paste_requires_text_editor")
        self.assertEqual(self.manager("type_and_enter","view0", data=block, code=1)["error"],"single_line_required")
        sent = self.manager("type_and_enter","view0",data=data)
        self.assertEqual(sent["execution"],"sent")
        self.assertEqual(self.manager("type_and_enter","view0",data=data,code=1)["error"],"view_mismatch")
        self.assertTrue(self.manager("paste",sent["view"],data=block)["dispatched"])
        self.assertEqual(self.manager("send",data=b"look\n")["view"], "view3")
        self.assertEqual((self.work/"writes").read_text(),"11")
        self.assert_disconnected(proc)

    def test_terminal_warns_before_consuming_incomplete_command(self):
        import pty
        import select
        import termios
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        saved = termios.tcgetattr(slave)
        program = """from desktop_session import guided_lines
with __import__('contextlib').closing(guided_lines()) as lines:
    for line in lines:
        if line is None:
            print("pending", flush=True)
        else:
            assert line == b"look\\n"
            print("complete", flush=True)
            break
"""
        with subprocess.Popen([sys.executable, "-B", "-c", program], cwd=DP.parent,
                              stdin=slave, stdout=subprocess.PIPE) as proc:
            try:
                os.write(master, b"look")
                self.assertTrue(select.select([proc.stdout], [], [], 3)[0])
                self.assertEqual(proc.stdout.readline(), b"pending\n")
                os.write(master, b"\n")
                out, _ = proc.communicate(timeout=3)
                self.assertEqual(out, b"complete\n")
                self.assertEqual(termios.tcgetattr(slave), saved)
            finally:
                if proc.poll() is None:
                    proc.kill()

    def test_command_cannot_be_sent_as_password(self):
        for line in (b'{"op":"quit"}', b'{"op":"screenshot"}',
                     b'{"address":"a","fingerprint":"b","password":"fixture-only"}'):
            with self.subTest(line=line):
                r = subprocess.run(self.cmd, input=line + b"\n", env=self.env,
                                   cwd=self.work, capture_output=True, timeout=5)
                self.assertNotEqual(r.returncode, 0)
                self.assertIn(b"desktop_expected_password", r.stderr)
                self.assertNotIn(b"Traceback", r.stderr)
                self.assertNotIn(b"fixture-only", r.stdout + r.stderr)

    def test_documented_pipe_example(self):
        doc = (SKILL / "references" / "connect.md").read_text(encoding="utf-8")
        example = doc.split("```python\n", 1)[1].split("```", 1)[0]
        run = subprocess.run(
            [sys.executable, "-c", example, str(DP), ADDRESS, PIN],
            env=self.env, cwd=self.work, input=b"fixture-only\n",
            capture_output=True, timeout=5, check=True,
        )
        self.assertEqual(run.stdout.strip(), b"1 1 False")
        self.assertEqual(run.stderr, b"")

    def test_reject_safety_code_before_password(self):
        r = subprocess.run(
            self.cmd[:-1] + [PIN[:16]], env=self.env, cwd=self.work,
            input=b"fixture-only\n", capture_output=True, timeout=5,
        )
        self.assertNotEqual(r.returncode, 0)
        self.assertIn(b"64-hex", r.stderr)
        self.assertNotIn(b"fixture-only", r.stdout + r.stderr)


if __name__ == "__main__":
    unittest.main()
