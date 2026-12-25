"""Test the unmodified MCP initialize message from an external client."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

DP = Path(__file__).resolve().parents[2] / 'skills/desktop-pilot/scripts/dp.py'


@unittest.skipUnless(os.name == 'posix', 'POSIX private files')
class LoginFile(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.login = self.root / 'private'
        self.login.write_bytes(b'{"password":"fixture-only"}')
        self.login.chmod(0o600)
        for tool in ('cli', 'agent', 'mcp', 'resident'):
            f = self.root / ('pilot-' + tool)
            f.write_text("""#!/usr/bin/env python3
import json, sys
auth = input()
assert not any('fixture-only' in arg for arg in sys.argv)
if sys.argv[1]=='--goal-stdin':
    assert sys.argv[3:]==['--write','--password-stdin']
    assert json.loads(auth)['password']=='fixture-only'
    assert json.loads(input())==dict(goal='请把城市填成Oslo，点击Apply')
    print('goal received')
    sys.exit(0)
if sys.argv[1]=='--task-mcp':
    assert sys.argv[0].endswith('pilot-agent')
    assert sys.argv[2].endswith('/profile')
    assert sys.argv[3]=='--write'
    if sys.argv[4]=='--password-stdin':
        assert json.loads(auth)['password']=='fixture-only'
    else:
        assert sys.argv[4]=='--invite-stdin' and auth=='pilot+ai://fixture-only'
elif sys.argv[1]=='--invite-stdin':
    assert auth=='pilot+ai://fixture-only'
else:
    assert sys.argv[1:]==['--password-stdin','--desktop','--write']
    assert json.loads(auth)['password']=='fixture-only'
assert json.loads(input())['method']=='initialize'
print('initialized',flush=True)
""")
            f.chmod(0o700)

    def call(self, *args):
        r = subprocess.run([sys.executable, DP, 'mcp', *args], cwd=self.root,
                           env=dict(os.environ, DESKTOP_PILOT_BIN=str(self.root)),
                           input=b'{"jsonrpc":"2.0","id":1,"method":"initialize"}\n',
                           capture_output=True, timeout=5)
        self.assertNotIn(b'fixture-only', r.stdout+r.stderr)
        return r.returncode, r.stdout

    def test_plain_goal(self):
        cmd = [sys.executable, DP, 'do', '--login-file', self.login,
               '--planner', self.root/'profile', '--write']
        goal = '请把城市填成Oslo，点击Apply'
        for args, body in [([goal], ''), (['-'], goal+'\n')]:
            r = subprocess.run(cmd+args, input=body, text=True, capture_output=True, timeout=5,
                               env=dict(os.environ, DESKTOP_PILOT_BIN=str(self.root)))
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(r.stdout.strip(), 'goal received')

    def test_initialize(self):
        self.assertEqual(self.call('--login-file', self.login, '--desktop','--write'), (0,b'initialized\n'))
        self.login.write_bytes(b'pilot+ai://fixture-only\r\n')
        self.assertEqual(self.call('--invite-file', self.login), (0,b'initialized\n'))

    def test_codex_session_config(self):
        import json
        client = self.root / 'client'
        client.write_text('#!/usr/bin/env python3\nimport json,sys\nprint(json.dumps(sys.argv[1:]))\n')
        client.chmod(0o700)
        args = json.loads(subprocess.check_output([
            sys.executable, DP.with_name('with-codex.py'), '--login-file', self.login,
            '--', client, 'exec', 'test prompt',
        ], cwd=self.root, env=dict(os.environ, DESKTOP_PILOT_BIN=str(self.root))))
        self.assertIn('env={DESKTOP_PILOT_BIN=', args[1])
        self.assertEqual(args[0], '-c')
        self.assertIn('mcp_servers.desktop_pilot=', args[1])
        self.assertIn(str(self.login), args[1])
        self.assertNotIn('fixture-only', args[1])
        self.assertIn('features.shell_tool=false', args)
        self.assertIn('features.unified_exec=false', args)
        self.assertEqual(args[-2:], ['exec', 'test prompt'])

    def test_guided_is_scoped_to_the_390_session(self):
        import json
        client = self.root / 'codex-390'
        client.write_text("""#!/usr/bin/env python3
import json, os, pathlib, sys
home = pathlib.Path(os.environ['CODEX_HOME'])
print(json.dumps([sys.argv, str(home), (home/'AGENTS.md').read_text()]))
sys.exit(7)
""")
        client.chmod(0o700)
        args = [sys.executable, DP.with_name('with-codex.py'), '--login-file', self.login,
                '--planner', self.root / 'profile', '--write', '--guided', '--', client,
                'exec', 'just explain']
        r = subprocess.run(args, cwd=self.root, env=dict(os.environ, HOME=str(self.root)),
                           capture_output=True, timeout=5)
        self.assertEqual(r.returncode, 7, r.stderr)
        argv, home, guide = json.loads(r.stdout)
        self.assertFalse(Path(home).exists())
        self.assertIn('mcp__desktop_pilot__desktop_run_task', guide)
        self.assertNotIn('fixture-only', guide)
        self.assertEqual(argv[-2:], ['exec', 'just explain'])
        self.assertNotIn('--guided', argv[2])
        self.assertIn('features.shell_tool=false', argv)

    def test_ephemeral_390_planner_defaults_to_guidance(self):
        import json
        client = self.root / 'codex-390'
        client.write_text("""#!/usr/bin/env python3
import json, os, pathlib, sys
home = pathlib.Path(os.environ['CODEX_HOME'])
guide = home/'AGENTS.md'
print(json.dumps([str(home), guide.read_text() if guide.exists() else '', sys.argv]))
""")
        client.chmod(0o700)
        def launch(options, command):
            return json.loads(subprocess.check_output([
                sys.executable, DP.with_name('with-codex.py'), '--login-file', self.login,
                *options, '--', client, *command,
            ], cwd=self.root, env=dict(os.environ, HOME=str(self.root), CODEX_HOME=str(self.root))))
        planner = ['--planner', self.root / 'profile', '--write']
        task = '请填表并提交'
        command = ['exec', '--ephemeral', task]
        for options, cmd in [(planner, command), (planner+['--goal', task], command[:-1])]:
            home, guide, argv = launch(options, cmd)
            self.assertFalse(Path(home).exists())
            self.assertIn('mcp__desktop_pilot__desktop_run_task', guide)
            self.assertIn('values', guide)
            self.assertEqual(argv[-1], task)
            self.assertNotIn(task, argv[2])
        for options, cmd in [(planner+['--inherit-home'], command), ([], command),
                             (planner, ['exec', task]), (planner, [])]:
            home, guide, argv = launch(options, cmd)
            self.assertEqual(home, str(self.root))
            self.assertFalse(guide)
            self.assertNotIn('--inherit-home', argv[2])

    def test_goal_only_reaches_client(self):
        import json
        client = self.root / 'client'
        client.write_text("#!/usr/bin/env python3\nimport json,sys\nprint(json.dumps(sys.argv[1:]))\n")
        client.chmod(0o700)
        args = json.loads(subprocess.check_output([
            sys.executable, DP.with_name('with-codex.py'), '--login-file', self.login,
            '--planner', self.root / 'profile', '--write', '--goal', 'fill and verify',
            '--', client, 'exec', '--ephemeral',
        ]))
        self.assertNotIn('fill and verify', args[1])
        self.assertIn('mcp__desktop_pilot__desktop_run_task', args[-1])
        self.assertTrue(args[-1].endswith('fill and verify'))

    def test_planner(self):
        args = ('--planner', self.root / 'profile')
        self.assertEqual(self.call('--login-file', self.login, *args), (2, b''))
        self.assertEqual(self.call('--login-file', self.login, '--planner', 'relative', '--write'), (2, b''))
        self.assertEqual(self.call('--login-file', self.login, *args, '--write'), (0, b'initialized\n'))
        self.login.write_bytes(b'pilot+ai://fixture-only\n')
        self.assertEqual(self.call('--invite-file', self.login, *args, '--write'), (0, b'initialized\n'))

    def test_reject_invalid_input(self):
        link = self.root / 'link'
        link.symlink_to(self.login)
        self.assertEqual(self.call('--login-file',link), (2,b''))
        self.assertEqual(self.call('--login-file',self.login,'--write'), (2,b''))
        self.login.chmod(0o640)
        self.assertEqual(self.call('--login-file',self.login), (2,b''))
        self.login.chmod(0o600)
        self.login.write_bytes(b'{}\n{}\n')
        self.assertEqual(self.call('--login-file',self.login), (2,b''))


if __name__ == '__main__':
    unittest.main()
