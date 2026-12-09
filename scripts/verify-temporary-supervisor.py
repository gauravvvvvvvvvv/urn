#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Windows-only synthetic crash-cleanup acceptance. No real profile or site."""
import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile
import time


def wait_for(predicate, seconds, label):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(.1)
    raise RuntimeError('timed out: ' + label)


def run(exe):
    if os.name != 'nt':
        raise RuntimeError('requires Windows')
    import psutil
    exe = exe.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='urn-supervisor-gate-') as directory:
        root = Path(directory)
        scratch = root/'scratch'
        scratch.mkdir()
        session, library = root/'normal-session', root/'normal-library'
        session.write_bytes(b'normal session sentinel')
        library.write_bytes(b'normal library sentinel')
        env = dict(os.environ, TEMP=str(scratch), TMP=str(scratch),
                   URN_SESSION_FILE=str(session), URN_LIBRARY_FILE=str(library),
                   URN_SITE_PROFILE_DIR=str(root/'forbidden-profile'))
        # Single-process mode isolates this cleanup gate from the separate
        # renderer job/transport acceptance. Test no real site or profile.
        env.pop('URN_EXPERIMENTAL_MULTIPROCESS', None)
        env.pop('URN_ADBLOCK_FILTERS', None)
        proc = subprocess.Popen([str(exe), '--temporary-supervisor'], cwd=exe.parent, env=env)
        child = None
        try:
            parent = psutil.Process(proc.pid)
            def direct_child():
                for candidate in parent.children():
                    try:
                        if Path(candidate.exe()).resolve() == exe and candidate.cmdline()[1:] == ['--temporary-window']:
                            return candidate
                    except (psutil.NoSuchProcess, psutil.AccessDenied):
                        continue
                return None
            child = wait_for(direct_child, 20, 'exact launched temporary host')
            def nested_root():
                dirs = [p for p in scratch.iterdir() if p.is_dir() and p.name.startswith('urn-temporary-')]
                if len(dirs) != 1:
                    return None
                nested = [p for p in dirs[0].iterdir() if p.is_dir() and p.name.startswith('urn-temporary-')]
                return nested[0] if len(nested) == 1 else None
            nested = wait_for(nested_root, 30, 'owned nested temporary root')
            (nested/'synthetic-crash-marker').write_bytes(b'synthetic')
            child.kill()
            child.wait(timeout=20)
            # Abnormal child exit must be reported as failure, while cleanup
            # succeeds. A stale root is never silently treated as a pass.
            if proc.wait(timeout=30) == 0:
                raise RuntimeError('supervisor hid abnormal child exit')
            if list(scratch.iterdir()):
                raise RuntimeError('supervisor left scratch files')
            if session.read_bytes() != b'normal session sentinel' or library.read_bytes() != b'normal library sentinel':
                raise RuntimeError('normal state modified')
            if (root/'forbidden-profile').exists():
                raise RuntimeError('normal profile unexpectedly opened')
            with exe.open('rb') as stream:
                print('EXE_SHA256=' + hashlib.file_digest(stream, 'sha256').hexdigest())
            print('URN_TEMPORARY_SUPERVISOR_CRASH_CLEANUP=PASS')
        finally:
            if child is not None:
                try:
                    if child.is_running():
                        child.kill()
                        child.wait(timeout=10)
                except psutil.NoSuchProcess:
                    pass
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=10)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    run(parser.parse_args().exe)
