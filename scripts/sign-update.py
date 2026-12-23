#!/usr/bin/env python3
"""Sign DesktopPilot's stable Windows + macOS update manifest off-server."""

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import tempfile

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

ROOT = Path(__file__).resolve().parents[1]
KEY = Path.home() / '.desktop-pilot-release' / 'ed25519.key'
PUBLIC = ROOT / 'live-core' / 'src' / 'update-key.b64'


def public_bytes(key):
    return base64.b64encode(key.public_key().public_bytes(
        serialization.Encoding.Raw, serialization.PublicFormat.Raw))


def initialize():
    """For the first release only. Never silently replace a trust anchor."""
    if PUBLIC.exists() or KEY.exists():
        raise SystemExit('A key already exists. Refusing to replace it.')
    KEY.parent.mkdir(mode=0o700, exist_ok=True)
    if KEY.parent.is_symlink() or KEY.parent.stat().st_mode & 0o077:
        raise SystemExit('Require a private key directory with mode 0700')
    key = Ed25519PrivateKey.generate()
    with os.fdopen(os.open(KEY, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), 'wb') as stream:
        stream.write(key.private_bytes(
            serialization.Encoding.Raw, serialization.PrivateFormat.Raw,
            serialization.NoEncryption()))
    with PUBLIC.open('xb') as stream:
        stream.write(public_bytes(key) + b'\n')


def package(path):
    size = path.stat().st_size
    if path.is_symlink() or not path.is_file() or not 0 < size <= 512 * 1024 * 1024:
        raise SystemExit(f'Invalid update package: {path.name}')
    digest = hashlib.sha256()
    with path.open('rb') as stream:
        for data in iter(lambda: stream.read(1024 * 1024), b''):
            digest.update(data)
    return {'bytes': size, 'sha256': digest.hexdigest()}


def sign(directory, output):
    if (KEY.parent.is_symlink() or KEY.parent.stat().st_mode & 0o077 or
            not stat.S_ISREG(KEY.lstat().st_mode) or KEY.stat().st_mode & 0o077):
        raise SystemExit('Require a private signing key and directory')
    key = Ed25519PrivateKey.from_private_bytes(KEY.read_bytes())
    if PUBLIC.read_bytes().strip() != public_bytes(key):
        raise SystemExit('Signing key does not match the embedded public key')
    metadata = (ROOT / 'viewer' / 'pubspec.yaml').read_text()
    version, build = re.search(r'^version: (\d+\.\d+\.\d+)\+(\d+)$', metadata, re.M).groups()
    names = [f'DesktopPilot-Windows-x64-{version}.zip',
             f'DesktopPilot-macOS-arm64-{version}.dmg']
    files = {name: package(directory / name) for name in names}
    payload = json.dumps({'app': 'DesktopPilot', 'schema': 1,
                          'version': version, 'build': int(build), 'files': files},
                         sort_keys=True, separators=(',', ':')).encode('ascii')
    data = {'payload': base64.b64encode(payload).decode(),
            'signature': base64.b64encode(key.sign(payload)).decode()}
    if output.name != 'desktop-pilot-update.json' or output.is_symlink():
        raise SystemExit('Expected an output file named desktop-pilot-update.json')
    with tempfile.NamedTemporaryFile('w', dir=output.parent, delete=False) as stream:
        json.dump(data, stream)
        stream.write('\n')
    os.chmod(stream.name, 0o644)
    os.replace(stream.name, output)
    print(f'Signed DesktopPilot {version} ({build})')


if __name__ == '__main__':
    if os.name != 'posix':
        raise SystemExit('Use a POSIX signing host with private file permissions')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--initialize', action='store_true')
    parser.add_argument('directory', type=Path, nargs='?')
    parser.add_argument('output', type=Path, nargs='?')
    args = parser.parse_args()
    if args.initialize and args.directory is None and args.output is None:
        initialize()
    elif not args.initialize and args.directory and args.output:
        sign(args.directory, args.output)
    else:
        parser.error('Specify release directory and output manifest')
