import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest


def encode(data):
    raw = json.dumps(data, sort_keys=True, separators=(",", ":")).encode()
    return "nix+json:" + base64.urlsafe_b64encode(raw).decode().rstrip("=") + "/bundle.tar.gz"


def package(prefix="/tmp/example prefix"):
    return {"format": 1, "name": "hello", "exec": "hello", "source": "nix:hello",
            "version": "1.0+abcdef", "prefix": prefix, "native": False,
            "locked": "github:NixOS/nixpkgs/" + "a" * 40,
            "attribute": "legacyPackages.x86_64-linux.hello",
            "outputs": ["/nix/store/" + "a" * 32 + "-hello-1.0"]}


class ProviderTests(unittest.TestCase):
    def test_declarative_nix_import(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            config = home / 'belka.toml'
            env = dict(os.environ, HOME=tmp, BELKA_TOML=str(config),
                       BELKA_PREFIX=str(home / 'prefix'), BELKA_STATE_DIR=str(home / 'state'),
                       BELKA_CACHE_DIR=str(home / 'cache'))

            def belka(*args):
                result = subprocess.run(['sh', str(Path(__file__).resolve().parents[1] / 'bin/belka'), *args],
                                        env=env, text=True, capture_output=True, timeout=15)
                self.assertEqual(result.returncode, 0, result.stderr)
                return result.stdout

            flake = 'flake:github:owner/repo#tool'
            lock = []
            for name, source, exe in [('hello', 'nix:hello', 'hello'), ('tool', flake, 'other')]:
                data = dict(package(env['BELKA_PREFIX']), name=name, source=source, exec=exe)
                token = encode(data)
                directory = home / 'state' / name
                directory.mkdir(parents=True)
                (directory / 'manifest').write_text(f'name={name}\nurl={token}\nversion=1\n')
                lock.append(f'{name}\t1\t{"a" * 64}\t{token}\n')
            belka('import')
            contents = config.read_text()
            self.assertIn(f'nix = [\n  "hello",\n  "{flake}",\n]', contents)
            self.assertNotIn('local =', contents)
            config.write_text('repos = []\n' + contents[contents.index('nix ='):])
            config.with_suffix('.lock').write_text(''.join(lock))
            self.assertIn(f'\tnix\t{flake}\tother\t', belka('__dc-resolve', '--offline'))
            belka('rm', 'tool')
            self.assertNotIn(flake, config.read_text())
            belka('add', 'nix:cargo')
            self.assertIn('nix\tcargo\tnix:cargo', belka('__dc-dump'))
            default = 'flake:github:owner/tool.box#default'
            belka('add', default)
            belka('add', default)
            self.assertEqual(config.read_text().count(default), 1)
            belka('rm', 'tool.box')
            self.assertNotIn(default, config.read_text())
            for source in ('flake:github:owner/tool/main', 'flake:git+https://example.org/tool.git?ref=dev'):
                belka('add', source)
                self.assertIn(source, config.read_text())
                belka('rm', 'tool')
                self.assertNotIn(source, config.read_text())

    def test_catalog_package_and_explicit_nix_sources_stay_separate(self):
        root = Path(__file__).resolve().parents[1]
        with tempfile.TemporaryDirectory() as temporary:
            sandbox = Path(temporary)
            (sandbox / "home").mkdir()
            (sandbox / "cache").mkdir()
            (sandbox / "tmp").mkdir()
            package_root = sandbox / "source/luciole-1.0.0"
            binary = package_root / "bin/luciole"
            binary.parent.mkdir(parents=True)
            binary.write_text("#!/bin/sh\nprintf 'luciole from catalog\\n'\n")
            binary.chmod(0o755)
            archive_path = sandbox / "luciole.tar.gz"
            with tarfile.open(archive_path, "w:gz") as archive:
                archive.add(package_root, arcname=package_root.name)
            checksum = hashlib.sha256(archive_path.read_bytes()).hexdigest()
            index_path = sandbox / "packages.tsv"
            index_path.write_text(
                f"luciole\t1.0.0\tfile://{archive_path}\t{checksum}\tLuciole\t"
                "luciole\tUtility\tY\ttar\t-\t-\n"
            )
            fakebin = sandbox / "fakebin"
            fakebin.mkdir()
            nix_calls = sandbox / "nix-calls"
            helper = fakebin / "belka-nix"
            helper.write_text(
                "#!/bin/sh\n"
                "[ \"${1:-}\" = gc ] && exit 0\n"
                f"printf called >> '{nix_calls}'\n"
                "exit 91\n"
            )
            helper.chmod(0o755)
            env = os.environ.copy()
            env.update({
                "HOME": str(sandbox / "home"),
                "XDG_CACHE_HOME": str(sandbox / "cache"),
                "TMPDIR": str(sandbox / "tmp"),
                "BELKA_PREFIX": str(sandbox / "prefix"),
                "BELKA_STATE_DIR": str(sandbox / "state"),
                "BELKA_CACHE_DIR": str(sandbox / "cache/belka"),
                "BELKA_SYSTEM_BIN": str(sandbox / "system-bin"),
                "BELKA_INDEX_URL": str(index_path),
                "BELKA_DEFAULT_PROVIDER": "nix",
                "BELKA_NIX_BIN": str(helper),
                "PATH": str(fakebin) + os.pathsep + os.defpath,
            })
            result = subprocess.run(
                ["sh", str(root / "bin/belka"), "install", "luciole"],
                env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                timeout=30,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertFalse(nix_calls.exists(), result.stdout + result.stderr)
            self.assertEqual(subprocess.check_output(
                [str(sandbox / "system-bin/luciole")], text=True,
                env={**env, "PATH": os.defpath},
            ).strip(), "luciole from catalog")
            self.assertTrue((sandbox / "system-bin/luciole").is_symlink())

            removed = subprocess.run(
                ["sh", str(root / "bin/belka"), "remove", "luciole"],
                env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                timeout=30,
            )
            self.assertEqual(removed.returncode, 0, removed.stdout + removed.stderr)
            self.assertFalse((sandbox / "system-bin/luciole").exists())

            public_command = sandbox / "system-bin/luciole"
            public_command.write_text("pre-existing command\n")
            env.update({
                "BELKA_PREFIX": str(sandbox / "conflict-prefix"),
                "BELKA_STATE_DIR": str(sandbox / "conflict-state"),
            })
            conflict = subprocess.run(
                ["sh", str(root / "bin/belka"), "install", "luciole"],
                env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                timeout=30,
            )
            self.assertNotEqual(conflict.returncode, 0)
            self.assertEqual(public_command.read_text(), "pre-existing command\n")
            self.assertFalse((sandbox / "conflict-prefix/bin/luciole").exists())
            public_command.unlink()

            index_path.write_text("other\t1.0.0\tfile:///missing\t-\tOther\n")
            nix_calls.unlink(missing_ok=True)
            env.update({
                "BELKA_PREFIX": str(sandbox / "fallback-prefix"),
                "BELKA_STATE_DIR": str(sandbox / "fallback-state"),
            })
            fallback = subprocess.run(
                ["sh", str(root / "bin/belka"), "install", "luciole"],
                env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                timeout=30,
            )
            self.assertNotEqual(fallback.returncode, 0)
            self.assertFalse(nix_calls.exists(), fallback.stdout + fallback.stderr)

            explicit_nix = subprocess.run(
                ["sh", str(root / "bin/belka"), "install", "nix:luciole"],
                env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                timeout=30,
            )
            self.assertNotEqual(explicit_nix.returncode, 0)
            self.assertTrue(nix_calls.exists(), explicit_nix.stdout + explicit_nix.stderr)
