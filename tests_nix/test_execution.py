import os
import subprocess
import shutil
import tempfile
import unittest
from pathlib import Path
from test_provider import encode, package

BIN = Path(__file__).resolve().parents[1] / "nix/target/release/belka-nix"
OUT = package()["outputs"][0]
SECOND = "/nix/store/" + "b" * 32 + "-icons"


def make_store(root):
    regular_dir = root / OUT.lstrip("/") / "bin"
    target_dir = root / SECOND.lstrip("/") / "bin"
    regular_dir.mkdir(parents=True)
    target_dir.mkdir(parents=True)

    regular = regular_dir / "regular"
    regular.write_text("#!/bin/sh\necho regular\n")
    regular.chmod(0o755)

    real = target_dir / "real"
    real.write_text("#!/bin/sh\necho real\n")
    real.chmod(0o755)

    # El enlace absoluto solo resuelve al destino cuando /nix/store está montado.
    (regular_dir / "abslink").symlink_to(SECOND + "/bin/real")
    (regular_dir / "rellink").symlink_to("../../" + Path(SECOND).name + "/bin/real")
    (regular_dir / "dangling").symlink_to(SECOND + "/bin/nope")
    (regular_dir / "adir").mkdir()
    nonexec = regular_dir / "nonexec"
    nonexec.write_text("no executable\n")


@unittest.skipUnless(os.getenv("BELKA_NIX_BWRAP") or shutil.which("bwrap"), "requiere bwrap")
class Execution(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.prefix = Path(tmp.name)
        self.root = self.prefix / 'nix-root'
        make_store(self.root)
        self.dest = self.prefix / 'tree'
        self.env = dict(os.environ, BELKA_PREFIX=tmp.name, BELKA_OFFLINE='1')
        self.data = dict(package(tmp.name), outputs=[OUT, SECOND])

    def test_launch(self):
        for exe, result in [('regular', 'regular'), ('abslink', 'real'), ('rellink', 'real')]:
            out = subprocess.check_output([BIN, 'run', '--prefix', self.prefix, OUT+'/bin/'+exe],
                                          env=self.env, text=True)
            self.assertEqual(out.strip(), result)

    def test_invalid_launch(self):
        for exe in ['dangling', 'adir', 'nonexec', '../bin/regular', 'missing']:
            with self.subTest(exe=exe):
                p = subprocess.run([BIN, 'run', '--prefix', self.prefix, OUT+'/bin/'+exe],
                                   env=self.env, capture_output=True)
                self.assertNotEqual(p.returncode, 0)

    def export(self):
        subprocess.run([BIN, 'export-assets', encode(self.data), self.dest],
                       env=self.env, check=True)

    def desktop(self, name='hello', icon='hello', exe='hello'):
        path = self.root / OUT.lstrip('/') / 'share/applications' / (name+'.desktop')
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(f'[Desktop Entry]\nExec={exe} %U\nIcon={icon}\n')
        return path

    def test_assets(self):
        self.desktop('aaa', exe='other')
        self.desktop()
        icons = self.root / SECOND.lstrip('/') / 'share/icons'
        icons.mkdir(parents=True)
        (icons / 'hello.png').symlink_to('/nix/store/missing')
        (icons / 'hello.svg').write_text('icon')
        self.export()
        self.assertFalse((self.dest / 'share/applications/aaa.desktop').exists())
        self.assertTrue((self.dest / 'share/applications/hello.desktop').exists())
        self.assertEqual((self.dest / 'share/icons/hello.svg').read_text(), 'icon')

    def test_absolute_link(self):
        icon = SECOND + '/share/pixmaps/hello.png'
        src = self.root / icon.lstrip('/')
        src.parent.mkdir(parents=True)
        src.write_bytes(b'icon')
        desktop = self.desktop(icon=icon, exe='other')
        desktop.rename(src.parent / 'real.desktop')
        desktop.symlink_to(SECOND+'/share/pixmaps/real.desktop')
        self.export()
        self.assertEqual((self.dest / 'share/pixmaps/hello.png').read_bytes(), b'icon')

    def test_missing_desktop(self):
        self.export()
        self.assertFalse((self.dest / 'share').exists())

    def test_bad_icon(self):
        self.desktop(icon=OUT+'/../../etc/passwd')
        self.export()
        self.assertEqual([p.name for p in self.dest.rglob('*') if p.is_file()], ['hello.desktop'])
