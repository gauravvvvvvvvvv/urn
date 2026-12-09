#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Install a checked local preview ZIP into a fresh, user-selected directory."""
import argparse
import hashlib
import importlib.util
import json
import os
import re
import shutil
import stat
import tempfile
import unittest
import zipfile
from pathlib import Path

spec=importlib.util.spec_from_file_location('pack_preview',Path(__file__).with_name('pack-preview.py'))
pack_preview=importlib.util.module_from_spec(spec);spec.loader.exec_module(pack_preview)


MAX_ARCHIVE = 8 * 1024**3 + 16 * 1024**2


def strict_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate manifest field: ' + key)
        result[key] = value
    return result


def verified_copy(source, snapshot, expected, limit=MAX_ARCHIVE):
    # Copy and hash the exact bytes that will be consumed, into a private
    # temporary file. Reading the original descriptor twice does not prevent
    # another process from modifying the archive between verification/use.
    h = hashlib.sha256()
    count = 0
    while block := source.read(1024 * 1024):
        count += len(block)
        if count > limit:
            raise ValueError('archive exceeds snapshot limit')
        h.update(block)
        snapshot.write(block)
    if h.hexdigest() != expected:
        raise ValueError('ZIP checksum mismatch')
    snapshot.seek(0)


def trusted_root(root):
    """Reject aliases before resolution. The tree must be host-controlled.

    This is a preflight, not protection against a hostile local process
    replacing ancestors concurrently. No elevated installation is supported.
    """
    if '..' in root.parts:
        raise ValueError('parent traversal in installation root')
    absolute = root.absolute()
    for part in [*reversed(absolute.parents), absolute]:
        info = part.lstat()
        if (not stat.S_ISDIR(info.st_mode) or stat.S_ISLNK(info.st_mode)
                or getattr(info, 'st_file_attributes', 0) & 0x400):
            raise ValueError('install root ancestry must be real directories')
    return absolute.resolve(strict=True)


def install(archive_path,root,expected):
    if not re.fullmatch('[a-f0-9]{64}',expected):raise ValueError('expected lowercase SHA-256')
    root=trusted_root(root)
    if not pack_preview.regular(archive_path):raise ValueError('archive must be a regular file')
    with archive_path.open('rb') as source, tempfile.TemporaryFile(mode='w+b', dir=root) as snapshot:
        verified_copy(source, snapshot, expected)
        with zipfile.ZipFile(snapshot) as archive:
            infos=archive.infolist();names=[i.filename for i in infos]
            if len(infos)>257 or len(set(n.lower() for n in names))!=len(names) or any(not pack_preview.safe_name(n) for n in names):raise ValueError('unsafe archive entries')
            if any(i.is_dir() or stat.S_ISLNK(i.external_attr>>16) or i.file_size>4*1024**3 for i in infos) or sum(i.file_size for i in infos)>8*1024**3:raise ValueError('unsupported archive entry or size')
            info=archive.getinfo('manifest.json')
            if info.file_size>1024*1024:raise ValueError('manifest too large')
            manifest=json.loads(archive.read(info), object_pairs_hook=strict_object);hashes=manifest.get('sha256')
            if manifest.get('scope')!='local development only' or not isinstance(hashes,dict) or not pack_preview.REQUIRED<=set(hashes) or set(names)!=set(hashes)|{'manifest.json'}:raise ValueError('not an exact local-preview package')
            destination=root/('URN-Preview-'+expected[:20])
            lock=root/('.urn-install-'+expected[:20]+'.lock')
            # All cooperating installers serialize publication of this digest.
            # A crash leaves a hidden staging directory and stale lock, never
            # a partially extracted advertised preview. No hostile-local race
            # protection is claimed; the install root must remain trusted.
            with lock.open('x',encoding='ascii') as stream:
                stream.write(str(os.getpid())+'\n')
            staging=None
            try:
                if os.path.lexists(destination):raise FileExistsError(destination)
                staging=Path(tempfile.mkdtemp(prefix='.urn-staging-',dir=root))
                for entry in infos:
                    with archive.open(entry) as src,(staging/entry.filename).open('xb') as dst:
                        shutil.copyfileobj(src,dst,1024*1024)
                        dst.flush();os.fsync(dst.fileno())
                _,verified_hashes=pack_preview.verified(staging)
                for name,checksum in verified_hashes.items():
                    with (staging/name).open('rb') as stream:
                        if hashlib.file_digest(stream,'sha256').hexdigest()!=checksum:raise ValueError('installed file mismatch: '+name)
                if os.path.lexists(destination):raise FileExistsError(destination)
                # Same-filesystem rename publishes the verified tree. Windows
                # refuses an existing target; POSIX relies on the trusted root
                # and cooperating digest lock (rename may replace empty dirs).
                os.rename(staging,destination)
                staging=None
                return destination
            finally:
                try:
                    if staging is not None:shutil.rmtree(staging)
                finally:lock.unlink()


class Tests(unittest.TestCase):
    def test_install_and_refuse_overwrite(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);stage=pack_preview.Tests().fixture(root);archive=root/'preview.zip'
            h=pack_preview.pack(stage,archive);target=root/'installed';target.mkdir()
            destination=install(archive,target,h)
            self.assertEqual((destination/'urn-browser.exe').read_bytes(),b'urn-browser.exe')
            with self.assertRaises(FileExistsError):install(archive,target,h)
            with self.assertRaises(ValueError):install(archive,target,'0'*64)
            self.assertEqual(list(target.iterdir()),[destination])

    def test_snapshot_isolated_from_later_source_mutation_and_bounded(self):
        import io
        source = io.BytesIO(b'original')
        snapshot = io.BytesIO()
        verified_copy(source, snapshot, hashlib.sha256(b'original').hexdigest())
        source.seek(0); source.write(b'modified')
        self.assertEqual(snapshot.read(), b'original')
        with self.assertRaises(ValueError):
            verified_copy(io.BytesIO(b'oversize'), io.BytesIO(), '0'*64, limit=4)

    def test_reject_duplicate_manifest_and_symlink(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);stage=pack_preview.Tests().fixture(root);archive=root/'duplicate.zip'
            manifest=stage/'manifest.json'
            manifest.write_text(manifest.read_text().replace('"scope":', '"scope":"local development only","scope":', 1))
            h=pack_preview.pack(stage,archive);target=root/'installed';target.mkdir()
            with self.assertRaises(ValueError):install(archive,target,h)
            self.assertFalse(list(target.iterdir()))
            try:
                link=root/'link';link.symlink_to(archive)
            except (OSError, NotImplementedError):
                return
            with self.assertRaises(ValueError):install(link,target,h)

    def test_reject_aliased_root_ancestor_and_parent_traversal(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);stage=pack_preview.Tests().fixture(root);archive=root/'preview.zip'
            h=pack_preview.pack(stage,archive);target=root/'installed';target.mkdir()
            child=target/'child';child.mkdir()
            with self.assertRaises(ValueError):install(archive,child/'..',h)
            alias=root/'alias'
            try: alias.symlink_to(target,target_is_directory=True)
            except (OSError, NotImplementedError): return
            with self.assertRaises(ValueError):install(archive,alias/'child',h)
            self.assertEqual(list(child.iterdir()),[])

    def test_publication_is_delayed_until_verified_and_failure_cleans_stage(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);stage=pack_preview.Tests().fixture(root);archive=root/'preview.zip'
            h=pack_preview.pack(stage,archive);target=root/'installed';target.mkdir()
            destination=target/('URN-Preview-'+h[:20])
            original=pack_preview.verified
            def inspect(staging):
                self.assertFalse(destination.exists())
                self.assertTrue(staging.name.startswith('.urn-staging-'))
                self.assertTrue((staging/'urn-browser.exe').is_file())
                raise ValueError('synthetic verification failure')
            with patch.object(pack_preview,'verified',side_effect=inspect):
                with self.assertRaises(ValueError):install(archive,target,h)
            self.assertEqual(list(target.iterdir()),[])
            with patch.object(pack_preview,'verified',wraps=original):
                self.assertEqual(install(archive,target,h),destination)
            self.assertEqual(list(target.iterdir()),[destination])

    def test_existing_empty_destination_and_stale_lock_preserved(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);stage=pack_preview.Tests().fixture(root);archive=root/'preview.zip'
            h=pack_preview.pack(stage,archive);target=root/'installed';target.mkdir()
            destination=target/('URN-Preview-'+h[:20]);destination.mkdir()
            with self.assertRaises(FileExistsError):install(archive,target,h)
            self.assertEqual(list(target.iterdir()),[destination]);destination.rmdir()
            lock=target/('.urn-install-'+h[:20]+'.lock');lock.write_text('stale',encoding='ascii')
            with self.assertRaises(FileExistsError):install(archive,target,h)
            self.assertEqual(lock.read_text(encoding='ascii'),'stale')
            self.assertEqual(list(target.iterdir()),[lock])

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
