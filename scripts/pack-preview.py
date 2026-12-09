#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Verify and archive an explicitly local URN preview; never publish or sign it."""
import argparse
import hashlib
import json
import re
import stat
import tempfile
import unittest
import zipfile
from pathlib import Path

REQUIRED = {'urn-browser.exe', 'libEGL.dll', 'libGLESv2.dll', 'LICENSE', 'Cargo.lock',
            'engine.lock', 'servo.lock', 'SECURITY.md', 'THIRD_PARTY_NOTICES.md',
            'BROWSER_NOTICES.md', 'DEVELOPMENT_ONLY.txt'}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def safe_name(name):
    return (isinstance(name, str) and re.fullmatch(r'[A-Za-z0-9_.-]{1,100}', name)
            and name not in ('.', '..') and not name.endswith('.')
            and not re.fullmatch(r'(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])', name.split('.')[0], re.I))


def regular(path):
    info = path.lstat()
    return stat.S_ISREG(info.st_mode) and not getattr(info, 'st_file_attributes', 0) & 0x400


def digest(data):
    return hashlib.sha256(data).hexdigest()


def verified(stage):
    manifest_path = stage / 'manifest.json'
    require(regular(manifest_path), 'manifest must be a regular file')
    raw = manifest_path.read_bytes()
    manifest = json.loads(raw)
    require(manifest.get('scope') == 'local development only', 'not a local preview manifest')
    hashes = manifest.get('sha256')
    require(isinstance(hashes, dict) and REQUIRED <= set(hashes), 'incomplete manifest')
    require(len(hashes) <= 256 and all(safe_name(n) for n in hashes), 'unsafe manifest name')
    require(len({n.lower() for n in hashes}) == len(hashes), 'case collision')
    require('manifest.json' not in {n.lower() for n in hashes}, 'manifest must not hash itself')
    require({p.name for p in stage.iterdir()} == set(hashes) | {'manifest.json'}, 'unexpected or missing staged entries')
    for name, expected in hashes.items():
        require(isinstance(expected, str) and re.fullmatch('[a-f0-9]{64}', expected), 'bad checksum format')
        require(regular(stage / name), f'not a regular file: {name}')
    return raw, hashes


def pack(stage, output):
    raw, hashes = verified(stage)
    # Recheck while streaming into the archive, not only before reading.
    # Exclusive creation prevents overwriting an existing package.
    require(not output.resolve().is_relative_to(stage.resolve()), 'output must be outside staged directory')
    created = False
    try:
        with output.open('xb') as file:
            created = True
            with zipfile.ZipFile(file, 'w', compression=zipfile.ZIP_STORED, allowZip64=True) as archive:
                for name in sorted(set(hashes) | {'manifest.json'}):
                    info = zipfile.ZipInfo(name, (1980,1,1,0,0,0))
                    info.create_system = 0
                    info.external_attr = 0x20
                    if name == 'manifest.json':
                        archive.writestr(info, raw)
                        continue
                    require(regular(stage / name), f'not a regular file: {name}')
                    h = hashlib.sha256()
                    with (stage / name).open('rb') as src, archive.open(info, 'w', force_zip64=True) as dst:
                        while block := src.read(1024*1024):
                            h.update(block)
                            dst.write(block)
                    require(h.hexdigest() == hashes[name], f'checksum mismatch: {name}')
        with zipfile.ZipFile(output) as archive:
            require(archive.testzip() is None, 'archive CRC failed')
        with output.open('rb') as file:
            return hashlib.file_digest(file,'sha256').hexdigest()
    except BaseException:
        if created: output.unlink(missing_ok=True)
        raise


class Tests(unittest.TestCase):
    def fixture(self, root):
        stage=root/'stage'; stage.mkdir()
        hashes={}
        for name in REQUIRED:
            data=name.encode(); (stage/name).write_bytes(data); hashes[name]=digest(data)
        (stage/'manifest.json').write_text(json.dumps({'scope':'local development only','sha256':hashes}),encoding='utf-8')
        return stage

    def test_determinism_and_no_overwrite(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory); stage=self.fixture(root)
            a,b=root/'a.zip',root/'b.zip'
            self.assertEqual(pack(stage,a),pack(stage,b))
            with self.assertRaises(FileExistsError): pack(stage,a)
            self.assertEqual(a.read_bytes(),b.read_bytes())

    def test_reject_extras_tampering_and_bad_names(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory); stage=self.fixture(root); out=root/'a.zip'
            (stage/'extra.dll').write_bytes(b'x')
            with self.assertRaises(ValueError): pack(stage,out)
            (stage/'extra.dll').unlink(); (stage/'urn-browser.exe').write_bytes(b'changed')
            with self.assertRaises(ValueError): pack(stage,out)
            self.assertFalse(out.exists())
            for name in ('../x','C:x','CON.txt','file.','a/b','a\\b'):
                self.assertFalse(safe_name(name))


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--stage',type=Path); p.add_argument('--output',type=Path)
    p.add_argument('--self-test',action='store_true'); args=p.parse_args()
    if args.self_test:
        return 0 if unittest.TextTestRunner(verbosity=2).run(unittest.defaultTestLoader.loadTestsFromTestCase(Tests)).wasSuccessful() else 1
    if not args.stage or not args.output: p.error('--stage and --output required')
    print('Local preview ZIP SHA-256:',pack(args.stage,args.output))
    return 0


if __name__=='__main__':
    raise SystemExit(main())
