"""Offline path and seal tests. Temporary placeholders only. No Editor, network or Roslyn."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import seed


class CompilerSeed(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name).resolve()
        self.root = self.tmp / 'QuickCompile'
        self.lab = self.root / 'Lab'
        seed.prepare(self.root)

    def populate(self):
        for key in [*seed.METAS,'ProjectSettings/ProjectSettings.asset',
                    'Library/ScriptAssemblies/Assembly-CSharp.dll']:
            target = self.lab / key
            target.parent.mkdir(parents=True,exist_ok=True)
            if key == seed.PACKAGE_META:
                target.write_bytes(seed.IMPORT_HEADER + b'a' * 32 + seed.IMPORT_BODY)
            else:
                target.write_bytes(b'offline test placeholder')
        (self.lab / seed.LOCK).write_text('{"dependencies":{}}')
        (self.root / 'bootstrap.log').write_text(
            f'{seed.VERSION}\n{seed.EDITOR}\n{self.lab}\n-batchmode -nographics -quit\n'
            'Csc Library/Bee/artifacts/test/Assembly-CSharp.dll\n')
        (self.root / 'bootstrap.exit').write_text('0\n')

    def test_only_the_generated_package_importer_is_allowed(self):
        self.populate()
        meta = self.lab / seed.PACKAGE_META
        value = meta.read_bytes()
        self.assertEqual(seed.inputs(self.root)[seed.PACKAGE_META], seed.digest(value))
        for wrong in [value + b'property', value.replace(b'PackageManifestImporter', b'DefaultImporter'),
                      value.replace(b'a' * 32, b'x' * 32), value.replace(b'a' * 32, b'a' * 31)]:
            meta.write_bytes(wrong)
            with self.assertRaises(ValueError):
                seed.inputs(self.root)
        meta.unlink()
        with self.assertRaises(ValueError):
            seed.inputs(self.root)

    def test_seed_must_be_new_and_cannot_be_a_nested_project(self):
        with self.assertRaises(FileExistsError):
            seed.prepare(self.root)
        for marker in ['.git','ProjectSettings/ProjectVersion.txt']:
            parent = self.tmp / marker.split('/')[0]
            path = parent / marker
            path.parent.mkdir(parents=True)
            path.touch()
            with self.assertRaises(ValueError):
                seed.prepare(parent / 'QuickCompile')
            self.assertFalse((parent / 'QuickCompile').exists())

    def test_missing_bootstrap_rejected_and_seal_exclusive(self):
        with self.assertRaises((ValueError, FileNotFoundError)):
            seed.seal(self.root)
        self.populate()
        seal = seed.seal(self.root)
        self.assertEqual(seal, seed.digest((self.root / 'seed.json').read_bytes()))
        with self.assertRaises(FileExistsError):
            seed.seal(self.root)

    def test_changed_editor_or_dirty_bootstrap_cannot_seal(self):
        self.populate()
        for name, content in [('bootstrap.exit','1\n'),('bootstrap.log','error CS0103\n')]:
            p = self.root / name
            original = p.read_text()
            p.write_text(original + content)
            with self.assertRaises(ValueError):
                seed.seal(self.root)
            p.write_text(original)
        self.assertFalse((self.root / 'seed.json').exists())

    def test_extra_editor_scripts_importers_or_folder_cannot_enter(self):
        self.populate()
        for rel in ('Assets/Extra.cs','Packages/com.studio.agentbridge/Editor.cs',
                    'ProjectSettings/Other.asset','Assets/Extra.meta','Temp/UnityLockfile','.git'):
            p = self.lab / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(b'fixture')
            with self.assertRaises(ValueError):
                seed.inputs(self.root)
            p.unlink()
        (self.lab / 'Assets/Extra').mkdir()
        with self.assertRaises(ValueError):
            seed.inputs(self.root)

    def test_symlink_and_hardlink_rejected_even_with_identical_bytes(self):
        self.populate()
        code = self.lab / seed.CODE
        other = self.tmp / 'original.cs'
        code.rename(other)
        for link in (os.symlink,os.link):
            link(other,code)
            with self.assertRaises(ValueError):
                seed.inputs(self.root)
            code.unlink()
        other.rename(code)
        scripts = code.parent
        scripts.rename(self.tmp / 'saved')
        scripts.symlink_to(self.tmp / 'saved',target_is_directory=True)
        with self.assertRaises(ValueError):
            seed.inputs(self.root)

    def test_package_source_changed_after_bootstrap(self):
        self.populate()
        lock = self.lab / seed.LOCK
        for entry in (dict(source='registry', version='0.0.1',dependencies={}),
                      dict(source='embedded', version='file:../outside', dependencies={})):
            lock.write_text(json.dumps({'dependencies':{'com.studio.agentbridge':entry}}))
            with self.assertRaises(ValueError):
                seed.inputs(self.root)

    def test_source_identity_and_settings_drift(self):
        self.populate()
        original = seed.inputs(self.root)
        settings = self.lab / 'ProjectSettings/ProjectSettings.asset'
        settings.write_bytes(b'changed offline placeholder')
        self.assertNotEqual(original,seed.inputs(self.root))
        for name, data in seed.SEED.items():
            p = self.lab / name
            p.write_bytes(data+b'x')
            with self.assertRaises(ValueError):
                seed.inputs(self.root)
            p.write_bytes(data)

    @unittest.skipUnless(sys.platform == 'darwin', 'macOS sandbox profile')
    def test_sandbox_denies_only_sentinel_among_seed_inputs(self):
        profile = Path(__file__).with_name('loopback.sb')
        for file, allowed in [(self.root/seed.FENCE,False),(self.lab/seed.CODE,True)]:
            p = subprocess.run(['/usr/bin/sandbox-exec','-f',profile,'/bin/cat',file],
                               capture_output=True,timeout=5)
            self.assertEqual(p.returncode==0,allowed)
            if allowed:
                self.assertEqual(p.stdout,seed.SEED[seed.CODE])


if __name__ == '__main__':
    unittest.main()
