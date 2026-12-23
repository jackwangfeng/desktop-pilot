"""Offline manifest generation with an isolated throwaway signer."""
import base64
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey


@unittest.skipUnless(os.name == 'posix', 'Release signing uses POSIX private file permissions')
class UpdateSigning(unittest.TestCase):
    def test_sign_offline(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            for folder in ['scripts', 'live-core/src', 'viewer']:
                (root / folder).mkdir(parents=True)
            script = root / 'scripts/sign-update.py'
            shutil.copyfile(Path(__file__).resolve().parents[1] / 'scripts/sign-update.py', script)
            (root / 'viewer/pubspec.yaml').write_text('version: 0.17.0+71\n')
            output = root / 'desktop-pilot-update.json'
            windows = 'DesktopPilot-Windows-x64-0.17.0.zip'
            mac = 'DesktopPilot-macOS-arm64-0.17.0.dmg'
            (root / windows).write_bytes(b'windows')
            (root / mac).write_bytes(b'macos')

            def run(*args):
                return subprocess.run(
                    [sys.executable, script, *args],
                    env={**os.environ, 'HOME': temp},
                    capture_output=True,
                ).returncode

            self.assertEqual(run('--initialize'), 0)
            self.assertNotEqual(run('--initialize'), 0)
            self.assertEqual(run(root, output), 0)
            envelope = json.loads(output.read_bytes())
            signed = base64.b64decode(envelope['payload'])
            public = Ed25519PublicKey.from_public_bytes(base64.b64decode(
                (root / 'live-core/src/update-key.b64').read_bytes()))
            public.verify(base64.b64decode(envelope['signature']), signed)
            entries = json.loads(signed)
            self.assertEqual(entries['build'], 71)
            self.assertEqual(set(entries['files']), {mac, windows})
            for name in [mac, windows]:
                data = (root / name).read_bytes()
                self.assertEqual(entries['files'][name], {
                    'bytes': len(data), 'sha256': hashlib.sha256(data).hexdigest()})
            (root / 'live-core/src/update-key.b64').write_text('bad')
            self.assertNotEqual(run(root, output), 0)


if __name__ == '__main__':
    unittest.main()
