#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Install a signed local preview without launching or changing active versions."""
import argparse
import hashlib
import importlib.util
import json
import os
import tempfile
import unittest
from pathlib import Path


def module(name, filename):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(filename))
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


verify_update = module('verify_update', 'verify-update.py')
install_preview = module('install_preview', 'install-preview.py')
STATE = '.urn-preview-sequence.json'
LOCK = '.urn-preview-update.lock'


def read_sequence(path):
    if not path.exists() and not path.is_symlink():
        return 0
    if not install_preview.pack_preview.regular(path):
        raise ValueError('invalid sequence state path')
    raw = verify_update.read_bounded(path, 1024)
    value = json.loads(raw, object_pairs_hook=install_preview.strict_object)
    if raw != verify_update.canonical(value):
        raise ValueError('noncanonical protected sequence state')
    if not isinstance(value, dict) or set(value) != {'format', 'channel', 'sequence'} or type(value['format']) is not int or value['format'] != 1 or value['channel'] != 'preview' or type(value['sequence']) is not int or not 0 <= value['sequence'] < 2**63:
        raise ValueError('invalid protected preview sequence state')
    return value['sequence']


def reserve(path, sequence):
    # Atomic same-directory replacement. A failed installation deliberately
    # does not lower this high-water mark. Filesystem crash durability and
    # OS protection of this directory still require Windows acceptance.
    fd, name = tempfile.mkstemp(prefix='.urn-sequence-', dir=path.parent)
    try:
        with os.fdopen(fd, 'wb') as stream:
            stream.write(verify_update.canonical({'format': 1, 'channel': 'preview', 'sequence': sequence}))
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(name, path)
        if os.name == 'posix':
            parent = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.fsync(parent)
            finally:
                os.close(parent)
    finally:
        Path(name).unlink(missing_ok=True)


def install(manifest, signature, key, fingerprint, installed_sequence, package, root):
    # Root, public key fingerprint and initial sequence must come from trusted
    # local configuration, not the download. This is not a hostile-local-user boundary.
    if type(installed_sequence) is not int or not 0 <= installed_sequence < 2**63:
        raise ValueError('invalid initial trusted sequence')
    root = install_preview.trusted_root(root)
    lock = root / LOCK
    # Existing lock (including stale lock after a crash) fails closed. Never
    # remove a lock that this process did not create.
    with lock.open('x', encoding='ascii') as stream:
        stream.write(str(os.getpid()) + '\n')
    try:
        state = root / STATE
        highwater = max(installed_sequence, read_sequence(state))
        checked = verify_update.verify(manifest, signature, key, fingerprint, highwater, 'preview', package)
        signed = checked['manifest']
        reserve(state, signed['sequence'])
        # The installer rehashes the archive on its own open descriptor and
        # verifies all extracted files; a swapped package cannot bypass the signed hash.
        destination = install_preview.install(package, root, signed['sha256'])
        return {'scope': 'signed local preview installed side-by-side; not activated', 'sequence': signed['sequence'], 'destination': str(destination), 'sha256': signed['sha256']}
    finally:
        lock.unlink()


class Tests(unittest.TestCase):
    def fixture(self, root, sequence=2, malformed=False):
        pack = install_preview.pack_preview
        stage = pack.Tests().fixture(root)
        package = root / 'URN-test.zip'
        if malformed:
            package.write_bytes(b'not a zip')
        else:
            pack.pack(stage, package)
        private, public = root / 'ephemeral.pem', root / 'public.pem'
        verify_update.openssl('genpkey', '-algorithm', 'ED25519', '-out', private)
        verify_update.openssl('pkey', '-in', private, '-pubout', '-out', public)
        fingerprint = hashlib.sha256(verify_update.openssl('pkey', '-pubin', '-in', public, '-outform', 'DER')).hexdigest()
        signed = dict(format=1, channel='preview', platform='windows-x86_64', sequence=sequence, version='0.1.0-dev', filename=package.name, size=package.stat().st_size, sha256=verify_update.digest(package))
        manifest, signature = root / 'manifest.json', root / 'signature.bin'
        manifest.write_bytes(verify_update.canonical(signed))
        verify_update.openssl('pkeyutl', '-sign', '-inkey', private, '-rawin', '-in', manifest, '-out', signature)
        destination = root / 'installed'; destination.mkdir()
        return manifest, signature, public, fingerprint, 1, package, destination

    def test_verified_install_and_rollback(self):
        with tempfile.TemporaryDirectory() as directory:
            args = self.fixture(Path(directory))
            result = install(*args)
            self.assertEqual(result['sequence'], 2)
            self.assertTrue((Path(result['destination']) / 'urn-browser.exe').is_file())
            self.assertEqual(read_sequence(args[-1] / STATE), 2)
            with self.assertRaises(ValueError): install(*args)
            self.assertFalse((args[-1] / LOCK).exists())

    def test_tamper_and_existing_lock(self):
        with tempfile.TemporaryDirectory() as directory:
            args = self.fixture(Path(directory))
            lock = args[-1] / LOCK; lock.write_text('other installer', encoding='ascii')
            with self.assertRaises(FileExistsError): install(*args)
            self.assertEqual(lock.read_text(encoding='ascii'), 'other installer')
            lock.unlink()
            args[-2].write_bytes(b'tampered')
            with self.assertRaises(ValueError): install(*args)
            self.assertFalse((args[-1] / STATE).exists())

    def test_corrupt_sequence_fails_closed(self):
        with tempfile.TemporaryDirectory() as directory:
            args = self.fixture(Path(directory))
            state = args[-1] / STATE
            for raw in (b'{"channel":"preview","format":1,"sequence":99,"sequence":0}\n',
                        b'{ "channel":"preview","format":1,"sequence":0 }\n',
                        b'{"channel":"stable","format":1,"sequence":0}\n'):
                state.write_bytes(raw)
                with self.assertRaises(ValueError): install(*args)
                self.assertEqual(state.read_bytes(),raw)
                self.assertEqual(list(args[-1].iterdir()),[state])

    def test_signed_install_rejects_aliased_ancestor_before_reservation(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory); args=self.fixture(root)
            child=args[-1]/'child';child.mkdir()
            alias=root/'alias'
            try: alias.symlink_to(args[-1],target_is_directory=True)
            except (OSError, NotImplementedError): return
            with self.assertRaises(ValueError): install(*args[:-1],alias/'child')
            self.assertEqual(list(child.iterdir()),[])

    def test_failed_signed_extraction_reserves_sequence(self):
        with tempfile.TemporaryDirectory() as directory:
            args = self.fixture(Path(directory), malformed=True)
            import zipfile
            with self.assertRaises(zipfile.BadZipFile): install(*args)
            self.assertEqual(read_sequence(args[-1] / STATE), 2)
            with self.assertRaises(ValueError): install(*args)
            self.assertEqual(list(args[-1].iterdir()), [args[-1] / STATE])


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for name in ('manifest', 'signature', 'key', 'package', 'root'):
        p.add_argument('--' + name, type=Path)
    p.add_argument('--key-sha256'); p.add_argument('--installed-sequence', type=int)
    p.add_argument('--self-test', action='store_true'); args = p.parse_args()
    if args.self_test:
        return int(not unittest.TextTestRunner(verbosity=2).run(unittest.defaultTestLoader.loadTestsFromTestCase(Tests)).wasSuccessful())
    if not all((args.manifest, args.signature, args.key, args.package, args.root, args.key_sha256)) or args.installed_sequence is None:
        p.error('manifest, signature, key, package, root, fingerprint and installed sequence required')
    print(json.dumps(install(args.manifest, args.signature, args.key, args.key_sha256, args.installed_sequence, args.package, args.root), indent=2))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
