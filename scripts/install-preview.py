#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Install a checked local preview ZIP into a fresh, user-selected directory."""
import argparse
import hashlib
import importlib.util
import json
import re
import shutil
import stat
import tempfile
import unittest
import zipfile
from pathlib import Path

spec=importlib.util.spec_from_file_location('pack_preview',Path(__file__).with_name('pack-preview.py'))
pack_preview=importlib.util.module_from_spec(spec);spec.loader.exec_module(pack_preview)


def install(archive_path,root,expected):
    if not re.fullmatch('[a-fA-F0-9]{64}', expected):
        raise ValueError('expected a SHA-256 digest')
    expected = expected.lower()
    root=root.resolve(strict=True)
    if not root.is_dir():raise ValueError('install root must be an existing directory')
    with archive_path.open('rb') as file:
        if hashlib.file_digest(file,'sha256').hexdigest()!=expected:raise ValueError('ZIP checksum mismatch')
        file.seek(0)
        with zipfile.ZipFile(file) as archive:
            infos=archive.infolist();names=[i.filename for i in infos]
            if len(infos)>257 or len(set(n.lower() for n in names))!=len(names) or any(not pack_preview.safe_name(n) for n in names):raise ValueError('unsafe archive entries')
            if any(i.is_dir() or stat.S_ISLNK(i.external_attr>>16) or i.file_size>4*1024**3 for i in infos) or sum(i.file_size for i in infos)>8*1024**3:raise ValueError('unsupported archive entry or size')
            info=archive.getinfo('manifest.json')
            if info.file_size>1024*1024:raise ValueError('manifest too large')
            manifest=json.loads(archive.read(info));hashes=manifest.get('sha256')
            if manifest.get('scope')!='local development only' or not isinstance(hashes,dict) or not pack_preview.REQUIRED<=set(hashes) or set(names)!=set(hashes)|{'manifest.json'}:raise ValueError('not an exact local-preview package')
            destination=root/('URN-Preview-'+expected[:20]);destination.mkdir()
            try:
                for entry in infos:
                    with archive.open(entry) as src,(destination/entry.filename).open('xb') as dst:
                        shutil.copyfileobj(src,dst,1024*1024)
                _,verified_hashes=pack_preview.verified(destination)
                for name,checksum in verified_hashes.items():
                    with (destination/name).open('rb') as stream:
                        if hashlib.file_digest(stream,'sha256').hexdigest()!=checksum:raise ValueError('installed file mismatch: '+name)
                return destination
            except BaseException:
                shutil.rmtree(destination)
                raise


class Tests(unittest.TestCase):
    def test_install_and_refuse_overwrite(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);stage=pack_preview.Tests().fixture(root);archive=root/'preview.zip'
            h=pack_preview.pack(stage,archive);target=root/'installed';target.mkdir()
            destination=install(archive,target,h.upper())
            self.assertEqual((destination/'urn-browser.exe').read_bytes(),b'urn-browser.exe')
            with self.assertRaises(FileExistsError):install(archive,target,h)
            with self.assertRaises(ValueError):install(archive,target,'0'*64)
            self.assertEqual(list(target.iterdir()),[destination])

    def test_reject_traversal_without_installing(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);archive=root/'bad.zip';target=root/'installed';target.mkdir()
            with zipfile.ZipFile(archive,'w') as z:z.writestr('../outside.txt','synthetic')
            with archive.open('rb') as f:h=hashlib.file_digest(f,'sha256').hexdigest()
            with self.assertRaises(ValueError):install(archive,target,h)
            self.assertFalse(list(target.iterdir()));self.assertFalse((root/'outside.txt').exists())


def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--archive',type=Path);p.add_argument('--root',type=Path);p.add_argument('--sha256');p.add_argument('--self-test',action='store_true');args=p.parse_args()
    if args.self_test:return 0 if unittest.TextTestRunner(verbosity=2).run(unittest.defaultTestLoader.loadTestsFromTestCase(Tests)).wasSuccessful() else 1
    if not all((args.archive,args.root,args.sha256)):p.error('--archive, --root and --sha256 required')
    print('Installed local preview:',install(args.archive,args.root,args.sha256))
    print('No executable launched, registry modified, or release trust established.')
    return 0

if __name__=='__main__':raise SystemExit(main())
