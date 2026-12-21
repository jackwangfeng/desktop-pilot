"""Development regression only. Invoke under Xvfb with a private D-Bus."""
import base64
import io
import json
import os
from pathlib import Path
import re
import subprocess as sp
import sys
import tempfile
import time

from PIL import Image

from ai_direct import service


def read_ticket(snapshot, mode):
    if mode != 'ocr':
        ticket, = [r['name'] for r in snapshot['controls'] if re.fullmatch(r'\d{6}', r['name'])]
        return ticket
    # Known layout. The baseline uses OCR only for the ticket and shares
    # the same input and confirmation API as the other two modes.
    image = Image.open(io.BytesIO(base64.b64decode(snapshot['png_base64'])))
    roi = image.crop((170, 78, 450, 136)).convert('L')
    buf = io.BytesIO()
    roi.resize((840, 174)).save(buf, format='PNG')
    ticket = sp.check_output(['tesseract', 'stdin', 'stdout', '--psm', '7', '-c',
                              'tessedit_char_whitelist=0123456789'],
                             input=buf.getvalue(), timeout=3).decode().strip()
    if not re.fullmatch(r'\d{6}', ticket):
        raise ValueError('unreadable')
    return ticket


def run(ip, folder, result):
    mode = result['mode']
    with service(sys.executable, 'tests/remote/gtk_panel.py') as app:
        xid = sp.check_output(['xdotool', 'search', '--sync', '--onlyvisible',
                               '--pid', str(app.pid)], timeout=6).splitlines()[0]
        time.sleep(.45)
        with service(sys.executable, 'scripts/remote_controls.py', xid,
                     'Remote GTK console', '--direct-ai', ip, '--allow-actions') as host, \
             service('target/release/pilot-cli', '--invite-stdin', 'session') as cli:
            invitation = host.stdout.readline()
            assert invitation.startswith('pilot+ai://')
            cli.stdin.write(invitation)
            result.update(calls=0, reply_bytes=0)
            start = time.monotonic()

            def call(op, **args):
                result['calls'] += 1
                cli.stdin.write(json.dumps(dict(op=op, **args))+'\n')
                cli.stdin.flush()
                line = cli.stdout.readline()
                result['reply_bytes'] += len(line.encode())
                data = json.loads(line)
                assert data['ok']
                return data

            def find(name):
                if mode == 'wait':
                    data = call('wait_for', name=name, timeout_ms=2500)
                    return dict(frame=data['frame'], id=data['control']['id'])
                deadline = time.monotonic()+2.5
                while time.monotonic() < deadline:
                    data = call('observe')
                    matches = [c for c in data['controls'] if c['name']==name and c['enabled']]
                    if matches:
                        row, = matches
                        return dict(frame=data['frame'], id=row['id'])
                    time.sleep(.08)
                raise TimeoutError()

            first = call('observe', image=mode == 'ocr')
            ticket = read_ticket(first, mode)
            field, = [c for c in first['controls'] if c['name']=='Ticket number']
            call('set_text', id=field['id'], frame=first['frame'], value=ticket)
            call('invoke', **find('Verify'))
            find('Verified')
            result['ms'] = round((time.monotonic()-start)*1000, 1)
            return (folder / 'receipt').read_text()==ticket


if __name__ == '__main__':
    modes = ['ocr', 'controls', 'wait']
    for i in range(6):
        order = modes[i % 3:] + modes[:i % 3]
        for mode in (order if i < 3 else reversed(order)):
            result = dict(round=i+1, mode=mode, ok=False)
            with tempfile.TemporaryDirectory() as tmp:
                os.environ.update(RUN=tmp, PILOT_TEST_DELAY_MS='240', OMP_THREAD_LIMIT='1')
                try:
                    result['ok'] = run(sys.argv[1], Path(tmp), result)
                except Exception as exc:
                    result['failure'] = type(exc).__name__
                log = Path(tmp) / 'submissions'
                result['submits'] = len(log.read_text().splitlines()) if log.exists() else 0
                result['ok'] &= result['submits']==1
                print(json.dumps(result), flush=True)
