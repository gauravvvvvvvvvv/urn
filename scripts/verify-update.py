#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Verify a local URN update candidate; never install, publish or sign it."""
import argparse
import hashlib
import json
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

FIELDS = {'format', 'channel', 'platform', 'sequence', 'version', 'filename', 'size', 'sha256'}
ED25519_SPKI = bytes.fromhex('302a300506032b6570032100')


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def openssl(*args):
    return subprocess.run(['openssl', *map(str, args)], check=True, capture_output=True, timeout=15).stdout


def canonical(value):
    return (json.dumps(value, sort_keys=True, separators=(',', ':'), ensure_ascii=True, allow_nan=False) + '\n').encode('ascii')


def read_bounded(path, limit):
    with path.open('rb') as stream:
        data = stream.read(limit + 1)
    require(len(data) <= limit, 'input exceeds size limit')
    return data


def validate(raw, installed, channel):
    value = json.loads(raw)
    require(isinstance(value, dict) and set(value) == FIELDS, 'invalid manifest fields')
    require(raw == canonical(value), 'noncanonical or duplicate manifest fields')
    require(type(value['format']) is int and value['format'] == 1, 'unsupported manifest format')
    require(channel in ('preview', 'stable') and value['channel'] == channel, 'wrong update channel')
    require(value['platform'] == 'windows-x86_64', 'wrong platform')
    require(type(installed) is int and installed >= 0, 'invalid trusted installed sequence')
    require(type(value['sequence']) is int and installed < value['sequence'] < 2**63, 'rollback or invalid sequence')
    require(isinstance(value['version'], str) and re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9.-]+)?', value['version']) and len(value['version']) <= 80, 'invalid version')
    require(isinstance(value['filename'], str) and re.fullmatch(r'URN-[A-Za-z0-9._-]{1,90}\.zip', value['filename']), 'unsafe package name')
    require(type(value['size']) is int and 0 < value['size'] <= 8 * 1024**3, 'invalid package size')
    require(isinstance(value['sha256'], str) and re.fullmatch('[0-9a-f]{64}', value['sha256']), 'invalid package digest')
    return value


def verify(manifest, signature, key, fingerprint, installed, channel, package):
    require(isinstance(fingerprint, str) and re.fullmatch('[0-9a-f]{64}', fingerprint), 'invalid trusted key fingerprint')
    raw = read_bounded(manifest, 16384)
    signed = read_bounded(signature, 64)
    require(len(signed) == 64, 'invalid Ed25519 signature size')
    public = read_bounded(key, 8192)
    with tempfile.TemporaryDirectory(prefix='urn-update-check-') as directory:
        root = Path(directory)
        m, s, k = root/'manifest', root/'signature', root/'public.pem'
        m.write_bytes(raw); s.write_bytes(signed); k.write_bytes(public)
        der = openssl('pkey', '-pubin', '-in', k, '-outform', 'DER')
        require(len(der) == 44 and der.startswith(ED25519_SPKI), 'expected Ed25519 publisher key')
        require(hashlib.sha256(der).hexdigest() == fingerprint, 'publisher key mismatch')
        try:
            openssl('pkeyutl', '-verify', '-pubin', '-inkey', k, '-rawin', '-in', m, '-sigfile', s)
        except subprocess.CalledProcessError as error:
            raise ValueError('manifest signature verification failed') from error
    value = validate(raw, installed, channel)
    require(package.name == value['filename'], 'package filename mismatch')
    require(package.is_file() and not package.is_symlink(), 'expected a regular local package')
    with package.open('rb') as stream:
        h = hashlib.sha256(); count = 0
        while block := stream.read(1024 * 1024):
            count += len(block)
            require(count <= value['size'], 'package larger than signed size')
            h.update(block)
    require(count == value['size'] and h.hexdigest() == value['sha256'], 'signed package size or checksum mismatch')
    return {'scope': 'verified candidate only; no installation or release approval', 'publisher_key_sha256': fingerprint, 'installed_sequence': installed, 'manifest': value}


class Tests(unittest.TestCase):
    def fixture(self, root):
        private, public = root/'ephemeral.pem', root/'public.pem'
        openssl('genpkey', '-algorithm', 'ED25519', '-out', private)
        openssl('pkey', '-in', private, '-pubout', '-out', public)
        fingerprint = hashlib.sha256(openssl('pkey', '-pubin', '-in', public, '-outform', 'DER')).hexdigest()
        package = root/'URN-test.zip'; package.write_bytes(b'synthetic package')
        value = dict(format=1, channel='preview', platform='windows-x86_64', sequence=2, version='0.1.0-dev', filename=package.name, size=package.stat().st_size, sha256=digest(package))
        manifest, signature = root/'manifest.json', root/'signature.bin'
        manifest.write_bytes(canonical(value))
        openssl('pkeyutl', '-sign', '-inkey', private, '-rawin', '-in', manifest, '-out', signature)
        return manifest, signature, public, fingerprint, package, value

    def test_valid_candidate_and_rollback(self):
        with tempfile.TemporaryDirectory() as directory:
            m,s,k,f,p,v = self.fixture(Path(directory))
            self.assertEqual(verify(m,s,k,f,1,'preview',p)['manifest'],v)
            for sequence in (2,3):
                with self.assertRaises(ValueError): verify(m,s,k,f,sequence,'preview',p)
            with self.assertRaises(ValueError): verify(m,s,k,f,1,'stable',p)
            with self.assertRaises(ValueError): verify(m,s,k,'0'*64,1,'preview',p)

    def test_tampering(self):
        with tempfile.TemporaryDirectory() as directory:
            m,s,k,f,p,v = self.fixture(Path(directory))
            original = p.read_bytes(); p.write_bytes(b'changed')
            with self.assertRaises(ValueError): verify(m,s,k,f,1,'preview',p)
            p.write_bytes(original); m.write_bytes(canonical({**v,'sequence':3}))
            with self.assertRaises(ValueError): verify(m,s,k,f,1,'preview',p)

    def test_strict_manifest(self):
        with tempfile.TemporaryDirectory() as directory:
            m,s,k,f,p,v = self.fixture(Path(directory))
            for bad in ({**v,'sequence':True},{**v,'filename':'../test.zip'},{**v,'platform':'linux'},{**v,'extra':0}):
                with self.assertRaises(ValueError): validate(canonical(bad),1,'preview')
            with self.assertRaises(ValueError): validate(m.read_bytes().replace(b'"format":1',b'"format":1,"format":1'),1,'preview')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for name in ('manifest','signature','key','package','output'):
        p.add_argument('--'+name,type=Path)
    p.add_argument('--key-sha256'); p.add_argument('--installed-sequence',type=int)
    p.add_argument('--channel',choices=('preview','stable')); p.add_argument('--self-test',action='store_true')
    args = p.parse_args()
    if args.self_test:
        return 0 if unittest.TextTestRunner(verbosity=2).run(unittest.defaultTestLoader.loadTestsFromTestCase(Tests)).wasSuccessful() else 1
    if not all((args.manifest,args.signature,args.key,args.package,args.output,args.key_sha256,args.channel)) or args.installed_sequence is None:
        p.error('manifest, signature, key, package, output, key fingerprint, installed sequence and channel required')
    result = verify(args.manifest,args.signature,args.key,args.key_sha256,args.installed_sequence,args.channel,args.package)
    with args.output.open('x',encoding='utf-8') as out:
        json.dump(result,out,indent=2); out.write('\n')
    print('Candidate verified; no installation performed.')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
