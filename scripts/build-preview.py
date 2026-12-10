#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Local Windows development build. Never installs patches or publishes artifacts."""
import argparse
from datetime import datetime, timezone
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
ENGINE = ROOT.parent / "urn-engine"
PATCHES = {
    "servo-net": "servo-net-0.8.0",
    "servo-constellation": "servo-constellation-0.8.0",
    "ipc-channel": "ipc-channel-0.23.1",
    "servo-storage": "servo-storage-0.8.0",
}
FEATURES = ["servo-multiprocess", "brave-content-blocking"]


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def git(repo, *args):
    return subprocess.check_output(
        ["git", "--no-pager", "-C", str(repo), *args], text=True
    ).strip()


def check_engine(features, servo_source):
    pin = tomllib.loads((ROOT / "engine.lock").read_text(encoding="utf-8"))
    require(ENGINE.is_dir(), "Expected the existing sibling urn-engine checkout.")
    revision = git(ENGINE, "rev-parse", "HEAD")
    result = subprocess.run([
        "git", "--no-pager", "-C", str(ENGINE), "merge-base", "--is-ancestor",
        pin["minimum_revision"], revision,
    ])
    require(result.returncode == 0, "Engine checkout does not contain the required native-preview revision.")
    root_manifest = tomllib.loads((ENGINE / "Cargo.toml").read_text(encoding="utf-8"))
    browser_manifest = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    patches = dict(PATCHES)
    if "response-metadata" in features:
        if servo_source:
            source = servo_source / "components/net/fetch/methods.rs"
        else:
            source = ENGINE / "upstream/vendor/servo-net-0.8.0/fetch/methods.rs"
        if 'pub mod urn_response_metadata {' not in source.read_text(encoding='utf-8'):
            raise RuntimeError('Apply the reviewed response-metadata patch first')
    for name, directory in patches.items():
        expected = ENGINE / "upstream" / "vendor" / directory
        require((expected / "Cargo.toml").is_file(),
                f"Missing {name} vendor source; use the engine's documented guarded patch installers.")
        for repo, manifest in ((ENGINE, root_manifest), (ROOT, browser_manifest)):
            path = manifest.get("patch", {}).get("crates-io", {}).get(name, {}).get("path")
            require(path is not None and (repo / path).resolve() == expected.resolve(),
                    f"{repo.name} does not resolve {name} to the expected local patched source.")
    require((ENGINE / "Cargo.lock").is_file(), "Missing engine lockfile.")
    require((ENGINE / "crates/urn-engine-sandbox/tests/ipc_registry.rs").is_file(),
            "Engine IPC registry tests are missing; finish the documented patch installation.")
    return revision


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def cargo_options(features, config, allow_network):
    arguments = []
    if features:
        arguments.extend(["--features", ",".join(features)])
    if config:
        arguments.extend(["--config", str(config)])
    if not allow_network:
        arguments.append("--offline")
    return arguments


def build(profile, allow_network, refresh_lock, log, features, servo_source, config):
    env = os.environ.copy()
    env.setdefault("CARGO_BUILD_JOBS", "1")
    env.setdefault("CARGO_TARGET_DIR", str(ENGINE / "target"))
    lock = ROOT / "Cargo.lock"
    fresh = not lock.exists()
    if fresh:
        # Keep previously selected versions whenever Cargo can reuse them.
        shutil.copy2(ENGINE / "Cargo.lock", lock)
    # Match the existing engine host build instead of forcing a new target cache.
    version = subprocess.check_output(["rustc", "-vV"], cwd=ROOT, env=env, text=True)
    require("host: x86_64-pc-windows-msvc" in version.splitlines(),
            "Use the pinned Windows x64 MSVC Rust host.")
    require(not env.get("CARGO_BUILD_TARGET") or env["CARGO_BUILD_TARGET"] == "x86_64-pc-windows-msvc",
            "Unexpected CARGO_BUILD_TARGET.")
    options = cargo_options(features, config, allow_network)
    if servo_source:
        metadata = ["cargo", "metadata", "--format-version", "1",
                    "--filter-platform", "x86_64-pc-windows-msvc", *options]
        if not fresh and not refresh_lock:
            metadata.append("--locked")
        graph = log.with_name(f"{log.stem}-cargo-metadata.json")
        with graph.open("wb") as stream:
            subprocess.run(metadata, cwd=ROOT, env=env, stdout=stream, check=True)
        subprocess.run(
            [sys.executable, str(ENGINE / "scripts/candidate-cargo.py"),
             "--source", str(servo_source), "--metadata", str(graph)],
            cwd=ROOT, env=env, check=True,
        )
    cmd = ["cargo", "build", "-p", "urn-browser", "--profile", profile,
           "--message-format=json-render-diagnostics", *options]
    if servo_source or (not fresh and not refresh_lock):
        cmd.append("--locked")
    print(" ".join(cmd), flush=True)
    exe = angle = None
    with log.open("w", encoding="utf-8") as out:
        proc = subprocess.Popen(cmd, cwd=ROOT, env=env, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, text=True,
                                encoding="utf-8", errors="replace")
        assert proc.stdout is not None
        for line in proc.stdout:
            out.write(line)
            try:
                item = json.loads(line)
            except json.JSONDecodeError:
                print(line, end="", flush=True)
                continue
            if item.get("reason") == "compiler-message":
                print(item.get("message", {}).get("rendered") or "", end="", flush=True)
            elif item.get("reason") == "compiler-artifact" and item.get("target", {}).get("name") == "urn-browser":
                if item.get("executable"):
                    exe = Path(item["executable"])
            elif item.get("reason") == "build-script-executed" and "#mozangle@" in item.get("package_id", ""):
                angle = Path(item["out_dir"])
        require(proc.wait() == 0, f"Cargo failed; see {log}. If only the seeded lock is stale, inspect it and use --refresh-lock.")
    require(exe is not None and exe.is_file(), "Cargo did not report a browser executable.")
    require(angle is not None and angle.is_dir(), "Cargo did not report the ANGLE runtime directory.")
    return exe, angle


def test_browser(profile, angle, allow_network, log, features, config, media_files=None):
    env = os.environ.copy()
    env.setdefault("CARGO_BUILD_JOBS", "1")
    env.setdefault("CARGO_TARGET_DIR", str(ENGINE / "target"))
    runtime_dirs = sorted({str(path.parent) for path in (media_files or {}).values()})
    env["PATH"] = os.pathsep.join([str(angle), *runtime_dirs, env.get("PATH", "")])
    cmd = ["cargo", "test", "--locked", "-p", "urn-browser", "--profile", profile]
    cmd.extend(cargo_options(features, config, allow_network))
    print(" ".join(cmd), flush=True)
    with log.open("w", encoding="utf-8") as out:
        proc = subprocess.Popen(cmd, cwd=ROOT, env=env, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, text=True,
                                encoding="utf-8", errors="replace")
        assert proc.stdout is not None
        for line in proc.stdout:
            out.write(line)
            print(line, end="", flush=True)
        require(proc.wait() == 0, f"Browser unit tests failed; see {log}.")


def stage(exe, angle, profile, revision, destination, features, servo_source, media_files=None):
    published = destination
    destination = published.with_name(published.name + "-staging")
    destination.mkdir()
    sources = {
        "urn-browser.exe": exe,
        "libEGL.dll": angle / "libEGL.dll",
        "libGLESv2.dll": angle / "libGLESv2.dll",
        "LICENSE": ROOT / "LICENSE",
        "Cargo.lock": ROOT / "Cargo.lock",
        "engine.lock": ROOT / "engine.lock",
        "servo.lock": ENGINE / "upstream/servo.lock",
        "SECURITY.md": ENGINE / "SECURITY.md",
        "THIRD_PARTY_NOTICES.md": ENGINE / "THIRD_PARTY_NOTICES.md",
        "BROWSER_NOTICES.md": ROOT / "THIRD_PARTY_NOTICES.md",
    }
    for license_name in ("LICENSE-MIT", "LICENSE-APACHE"):
        sources[f"ipc-channel-{license_name}"] = ENGINE / "upstream/vendor/ipc-channel-0.23.1" / license_name
    for name, source in (media_files or {}).items():
        require(name not in sources, f"Media runtime conflicts with staged file: {name}")
        sources[name] = source
    for name, source in sources.items():
        require(source.is_file(), f"Missing preview resource: {name}")
        shutil.copy2(source, destination / name)
    (destination / "DEVELOPMENT_ONLY.txt").write_text(
        "Controlled development only; actual Servo renderer sandboxing is NOT verified.\n"
        "Use trusted local fixtures. Do not enter credentials or browse untrusted sites.\n"
        "Incomplete license inventory; do not redistribute as a release.\n",
        encoding="utf-8",
    )
    hashes = {p.name: digest(p) for p in sorted(destination.iterdir()) if p.is_file()}
    manifest = {
        "scope": "local development only",
        "browser_revision": git(ROOT, "rev-parse", "HEAD"),
        "engine_revision": revision,
        "browser_dirty": bool(git(ROOT, "status", "--porcelain")),
        "engine_dirty": bool(git(ENGINE, "status", "--porcelain")),
        "profile": profile,
        "features": FEATURES + features,
        "media_runtime": sorted(media_files or {}),
        "servo_source": "local-combined" if servo_source else "registry-with-vendor-overrides",
        "sha256": hashes,
    }
    (destination / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    for name, checksum in hashes.items():
        require(digest(destination / name) == checksum, f"Staged checksum mismatch: {name}")
    destination.rename(published)
    print(f"Development preview: {published / 'urn-browser.exe'}", flush=True)


def media_runtime(args, servo_source):
    """Fail before a build if the selected runtime cannot be staged."""
    if not args.media_gstreamer:
        require(not args.gst_root and not args.gst_servo_checkout,
                "GStreamer paths require --media-gstreamer.")
        return {}
    require(args.gst_root and (args.gst_servo_checkout or servo_source),
            "--media-gstreamer requires --gst-root and --gst-servo-checkout (or --servo-source).")
    helper = ENGINE / "scripts/stage-gstreamer.py"
    spec = importlib.util.spec_from_file_location("urn_stage_gstreamer", helper)
    require(spec is not None and spec.loader is not None, "Media staging helper unavailable.")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.browser_runtime_files(args.gst_servo_checkout or servo_source, args.gst_root)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=("dev", "dev-optimized", "release"), default="dev")
    parser.add_argument("--allow-network", action="store_true", help="Permit Cargo dependency downloads.")
    parser.add_argument("--refresh-lock", action="store_true", help="Allow Cargo to reconcile a stale browser lockfile.")
    parser.add_argument("--response-metadata", action="store_true", help="Require the reviewed response metadata override.")
    parser.add_argument("--persistent-profile", action="store_true", help="Require the reviewed storage override and build with persistent-profile.")
    parser.add_argument("--local-debugger", action="store_true", help="Build the controlled local actor experiment.")
    parser.add_argument("--owned-download", action="store_true", help="Build the host-owned download experiment.")
    parser.add_argument("--servo-source", type=Path, help="Patched pinned Servo source checkout for combined builds.")
    parser.add_argument("--servo-config", type=Path, help="Cargo override file generated for --servo-source.")
    parser.add_argument("--webgl", action="store_true", help="Enable Servo's upstream WebGL backend.")
    parser.add_argument("--webgpu", action="store_true", help="Enable Servo's upstream WebGPU backend.")
    parser.add_argument("--experimental-webrtc", action="store_true", help="Opt in to WebRTC; also builds and stages GStreamer.")
    parser.add_argument("--experimental-service-workers", action="store_true", help="Opt in to partial upstream service-worker support.")
    parser.add_argument("--media-gstreamer", action="store_true", help="Enable upstream GStreamer media backend and stage its pinned runtime.")
    parser.add_argument("--gst-root", type=Path, help="Trusted local x64 MSVC GStreamer 1.22.8 SDK/runtime.")
    parser.add_argument("--gst-servo-checkout", type=Path, help="Checkout containing the pinned upstream packaging inventory.")
    parser.add_argument("--test", action="store_true", help="Run locked browser unit tests using the built ANGLE runtime.")
    args = parser.parse_args()
    if args.experimental_webrtc:
        args.media_gstreamer = True
    require(sys.platform == "win32" and sys.maxsize > 2**32, "Use x64 Python on Windows in the existing compiler shell.")
    servo_source = args.servo_source.resolve(strict=True) if args.servo_source else None
    config = args.servo_config.resolve(strict=True) if args.servo_config else None
    require(bool(servo_source) == bool(config), "Use --servo-source and --servo-config together.")
    require(not (args.local_debugger or args.owned_download) or servo_source,
            "Local debugger and owned downloads require the reviewed combined Servo source.")
    features = [name for name in ("persistent-profile", "response-metadata", "local-debugger", "owned-download",
                                   "webgl", "webgpu", "media-gstreamer",
                                   "experimental-webrtc", "experimental-service-workers")
                if getattr(args, name.replace("-", "_"))]
    revision = check_engine(features, servo_source)
    media_files = media_runtime(args, servo_source)
    stamp = datetime.now(timezone.utc).strftime("%Y%m%d-%H%M%S-%f")
    preview = ROOT / "target/preview"
    preview.mkdir(parents=True, exist_ok=True)
    exe, angle = build(args.profile, args.allow_network, args.refresh_lock,
                       preview / f"{stamp}.log", features, servo_source, config)
    if args.test:
        test_browser(args.profile, angle, args.allow_network,
                     preview / f"{stamp}-tests.log", features, config, media_files)
    stage(exe, angle, args.profile, revision, preview / stamp, features, servo_source, media_files)


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, subprocess.CalledProcessError, ValueError) as error:
        print(f"URN preview: {error}", file=sys.stderr)
        sys.exit(1)
