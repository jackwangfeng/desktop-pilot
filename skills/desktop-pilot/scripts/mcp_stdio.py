"""Prepend a private login to the native stream, keeping MCP stdin standard."""
import os
import stat
import sys
import subprocess
import threading


def private_line(path):
    if os.name != 'posix' or not os.path.isabs(path):
        raise ValueError('Use an absolute private login file on Linux or macOS')
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, 'rb') as source:
        info = os.fstat(fd)
        if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid()
                or info.st_mode & 0o077 or info.st_nlink != 1):
            raise ValueError('Expected an owned, private regular file (0600)')
        data = source.read(16385)
    line = data.removesuffix(b'\n').removesuffix(b'\r')
    if len(data) > 16384 or not line.strip() or b'\n' in line or b'\r' in line:
        raise ValueError('Expected a single credential line')
    return line + b'\n'


def planner(tail):
    return (len(tail) == 3 and tail[0] == '--planner'
            and os.path.isabs(tail[1]) and tail[2] == '--write')


def credential(mode, path):
    prefix = private_line(path)
    invite = mode == '--invite-file'
    if not prefix.startswith(b'pilot+ai://' if invite else b'{'):
        raise ValueError('Credential type does not match the selected mode')
    return prefix, '--invite-stdin' if invite else '--password-stdin'


def run_task(agent, args, *, goal_only=False):
    if goal_only:
        if len(args) != 6:
            raise ValueError('Expected a single form instruction or - for stdin')
        args, text = args[:-1], args[-1]
    if (len(args) != 5 or args[0] not in ('--login-file', '--invite-file')
            or not planner(args[2:])):
        raise ValueError('Expected (--login-file PATH | --invite-file PATH) --planner PROFILE --write')
    prefix, auth = credential(*args[:2])
    if goal_only:
        import json
        if text == '-':
            text = sys.stdin.buffer.read(4097).decode('utf-8').removesuffix('\n').removesuffix('\r')
        if not text.strip() or len(text.encode('utf-8')) > 4096:
            raise ValueError('Expected a form instruction up to 4096 bytes')
        body = json.dumps({'goal': text}, ensure_ascii=False).encode()
    else:
        body = sys.stdin.buffer.read(65537)
    if not body.strip() or len(body) > 65536:
        raise ValueError('Expected a single task JSON on stdin (up to 64 KiB)')
    cmd = [agent, '--goal-stdin' if goal_only else '--task-stdin', args[3], '--write', auth]
    return subprocess.run(cmd, input=prefix + body).returncode


def start(binary, args, agent=None):
    if len(args) < 2:
        raise ValueError('Expected --login-file PATH or --invite-file PATH')
    mode, path, *tail = args
    invite = mode == '--invite-file'
    if not planner(tail) and ((invite and tail) or tail not in ([], ['--desktop'], ['--desktop', '--write'])):
        raise ValueError('Expected --login-file PATH [--desktop [--write]] or --invite-file PATH')
    prefix, auth = credential(mode, path)
    cmd = [binary, auth, *tail]
    if planner(tail):
        cmd = [agent, '--task-mcp', tail[1], '--write', auth]
    proc = subprocess.Popen(cmd, stdin=subprocess.PIPE)

    def relay():
        try:
            while block := os.read(0, 65536):
                proc.stdin.write(block)
                proc.stdin.flush()
        except BrokenPipeError:
            pass
        finally:
            try:
                proc.stdin.close()
            except BrokenPipeError:
                pass

    try:
        proc.stdin.write(prefix)
        proc.stdin.flush()
        del prefix
        threading.Thread(target=relay, daemon=True).start()
        return proc.wait()
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()
