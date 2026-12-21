"""Run inside an isolated Xvfb + dbus-run-session. Never print invitations."""
import json
import os
import re
import subprocess as sp
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path


@contextmanager
def service(*args):
    with sp.Popen(args, stdin=sp.PIPE, stdout=sp.PIPE, text=True) as child:
        try:
            yield child
        finally:
            child.terminate()


def exercise(invitation, writable, cli_cmd=('target/release/pilot-cli',)):
    assert invitation.startswith('pilot+ai://')
    with service(*cli_cmd, '--invite-stdin', 'session') as cli:
        cli.stdin.write(invitation)

        def call(op, **args):
            cli.stdin.write(json.dumps(dict(op=op, **args)) + '\n')
            cli.stdin.flush()
            line = cli.stdout.readline()
            assert line, op
            result = json.loads(line)
            assert result['ok'], (op, result.get('error'))
            return result

        start = time.monotonic()
        first = call('observe')
        rows = first['controls']
        assert first['window']['xid'] == 1 and first['window']['rect'][:2] == [0, 0]
        assert 'Remote GTK console' not in str(rows)
        assert all(c['id'].startswith('c') for c in rows)
        if not writable:
            assert not any(c['actions'] for c in rows)
            print('read-only OK', len(rows))
            return
        ticket, = [c['name'] for c in rows if re.fullmatch(r'\d{6}', c['name'])]
        field, = [c for c in rows if c['name'] == 'Ticket number']
        call('set_text', id=field['id'], frame=first['frame'], value=ticket)
        button = call('wait_for', name='Verify', timeout_ms=2000)
        result = call('act_and_wait', id=button['control']['id'], frame=button['frame'],
                      action='invoke', expect={'name':'Verified', 'stable_ms':100})
        assert result['verified'] and result['acknowledged'] and result['polls'] >= 2
        print('verified', round(1000*(time.monotonic()-start)), 'ms')
        return ticket


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as folder:
        os.environ['RUN'] = folder
        cli_cmd = sys.argv[2:] or ['target/release/pilot-cli']
        with service(sys.executable, 'tests/remote/gtk_panel.py') as app:
            xid = sp.check_output(['xdotool', 'search', '--sync', '--onlyvisible',
                                   '--pid', str(app.pid)], timeout=6).splitlines()[0]
            time.sleep(.5)
            for write in (False, True):
                with service(sys.executable, 'scripts/remote_controls.py', xid,
                             'Remote GTK console', '--direct-ai', sys.argv[1],
                             *(['--allow-actions'] if write else [])) as host:
                    ticket = exercise(host.stdout.readline(), write, cli_cmd)
            assert (Path(folder) / 'receipt').read_text() == ticket
            if 'PILOT_TEST_DELAY_MS' in os.environ:
                assert (Path(folder) / 'submissions').read_text().splitlines() == ['1']
                print('Delayed response, exactly one submission')
            print('GTK receipt OK')
