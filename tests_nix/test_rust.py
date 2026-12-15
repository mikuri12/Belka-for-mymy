import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / 'nix/target/release/belka-nix'
OUT = '/nix/store/' + 'a' * 32 + '-hello'


class RustProvider(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.env = dict(os.environ, HOME=tmp.name, BELKA_PREFIX=tmp.name,
                        BELKA_CACHE_DIR=tmp.name, BELKA_STATE_DIR=tmp.name,
                        BELKA_OFFLINE='1', BELKA_NIX_REFRESH='0')

    def call(self, *args, success=True):
        p = subprocess.run([BIN, *args], env=self.env, capture_output=True, text=True, timeout=10)
        self.assertEqual(p.returncode == 0, success, p.stderr)
        return p.stdout.strip() if success else p.stderr

    def test_names(self):
        self.assertEqual(self.call('name', 'flake:github:owner/repo'), 'repo')
        self.assertEqual(self.call('name', 'nix:pkgs.hello'), 'hello')
        self.call('name', 'nix:../../etc/passwd', success=False)
        self.call('metadata', 'nix+json:bad/bundle.tar.gz', success=False)

    def test_tokens_reject_bad_fields(self):
        from test_provider import encode, package
        for key, value in [('outputs', [OUT+'/../bad']), ('exec', 'a;echo bad'),
                           ('name', '../bad'), ('prefix', 'relative'), ('format', 5)]:
            self.call('metadata', encode(dict(package(), **{key: value})), success=False)

    def test_offline(self):
        from test_provider import package
        self.assertIn('offline', self.call('resolve', 'nix:hello', 'hello', success=False))
        key = json.dumps(['nix:hello', 'hello', None, str(self.home), False], separators=(',', ':'))
        cache = self.home / 'nix/resolutions'
        cache.mkdir(parents=True)
        data = package(str(self.home))
        (cache / (hashlib.sha256(key.encode()).hexdigest()+'.json')).write_text(json.dumps(data))
        row = self.call('resolve', 'nix:hello', 'hello')
        self.assertEqual(row, self.call('resolve', 'nix:hello', 'hello'))
        version, token, sha, exe = row.split('\t')
        self.assertEqual((version, exe), (data['version'], 'hello'))
        self.assertEqual(len(sha), 64)
        self.assertEqual(self.call('metadata', token), 'nix:hello\thello')
        self.assertEqual(self.call('source', token), 'nix:hello')
        self.call('archive', token, self.home/'adapter', success=False)
        self.assertFalse((self.home/'adapter').exists())

    def test_gc_retains_manifest_backup_and_generation(self):
        from test_provider import encode, package
        db = self.home / 'nix-root/nix/var/nix'
        (db / 'db').mkdir(parents=True)
        (db / 'db/db.sqlite').touch()
        roots = db / 'gcroots/belka'
        for name in ['manifest', 'manifest.bak', 'generation']:
            data = dict(package(str(self.home)), name=name)
            raw = json.dumps(data, sort_keys=True, separators=(',', ':')).encode()
            (roots / hashlib.sha256(raw).hexdigest()).mkdir(parents=True)
            if name == 'generation':
                meta = self.home / 'generations/1/meta'
                meta.mkdir(parents=True)
                (meta / 'packages.tsv').write_text(f'g\t1\tsha\t{encode(data)}\n')
            else:
                (self.home / 'pkg').mkdir(exist_ok=True)
                (self.home / 'pkg' / name).write_text(f'url={encode(data)}\n')
        self.call('gc')
        self.assertEqual(len(list(roots.iterdir())), 3)
        (roots / 'obsolete').mkdir()
        self.assertIn('offline', self.call('gc', success=False))
        self.assertIn('offline', self.call('gc', success=False))
        self.assertEqual(len(list(roots.iterdir())), 3)

    def test_legacy_launcher(self):
        import sys
        helper = ROOT / 'libexec/belka_nix.py'
        self.assertEqual(subprocess.check_output([sys.executable, helper, 'name', 'nix:hello'],
                                                 text=True).strip(), 'hello')
