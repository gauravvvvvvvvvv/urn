#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Build and test integrated browser services locally, without GitHub Actions.

Run in the existing x64 MSVC environment configured by urn-engine's
enter-windows-dev.ps1. An existing Servo Git checkout supplies the pinned
commit; this creates a separate worktree and never resets the original.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tomllib
from datetime import datetime, timezone

ROOT = Path(__file__).resolve().parents[1]
ENGINE = ROOT.parent / "urn-engine"
FRONTEND = ROOT / "experiments/urn-slint"
PIN = "4e136d8ef31b7c4748fbfac606ca463f3efd7537"
TARGET = "x86_64-pc-windows-msvc"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def capture(cmd, cwd):
    return subprocess.check_output(cmd, cwd=cwd, text=True, encoding="utf-8").strip()


def logged(cmd, cwd, log, env=None, json_lines=False):
    print("+ " + subprocess.list2cmdline([str(x) for x in cmd]), flush=True)
    artifacts = []
    with log.open("x", encoding="utf-8") as out:
        with subprocess.Popen(cmd, cwd=cwd, env=env, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, text=True,
                              encoding="utf-8", errors="replace") as child:
            for line in child.stdout:
                out.write(line)
                out.flush()
                if json_lines:
                    try:
                        item = json.loads(line)
                    except json.JSONDecodeError:
                        print(line.rstrip(), flush=True)
                        continue
                    reason = item.get("reason")
                    if reason in ("compiler-artifact", "build-script-executed"):
                        artifacts.append(item)
                    elif reason == "compiler-message":
                        message = item.get("message", {}).get("rendered")
                        if message:
                            print(message, end="", flush=True)
                else:
                    print(line.rstrip(), flush=True)
            require(child.wait() == 0, f"command failed; see {log}")
    return artifacts


def metadata(cmd, cwd, output, env):
    print("+ " + subprocess.list2cmdline(cmd), flush=True)
    with output.open("x", encoding="utf-8") as out, output.with_suffix(".stderr.log").open("x", encoding="utf-8") as err:
        result = subprocess.run(cmd, cwd=cwd, env=env, stdout=out, stderr=err)
    require(result.returncode == 0, f"Cargo metadata failed; see {output.with_suffix('.stderr.log')}")


def resolve_build_artifacts(artifacts):
    exes = {Path(item["executable"]) for item in artifacts
            if item.get("reason") == "compiler-artifact"
            and item.get("target", {}).get("name") == "urn-slint"
            and item.get("executable")}
    angles = {Path(item["out_dir"]) for item in artifacts
              if item.get("reason") == "build-script-executed"
              and "mozangle" in item.get("package_id", "")
              and item.get("out_dir")}
    valid = sorted(path for path in angles if (path / "libEGL.dll").is_file()
                   and (path / "libGLESv2.dll").is_file())
    require(len(exes) == 1 and next(iter(exes)).is_file(), "Cargo did not report one URN executable")
    require(len(valid) == 1, "Could not identify one ANGLE runtime from this build's Cargo artifacts")
    return next(iter(exes)), valid[0]


def sha256(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--servo-checkout", type=Path, required=True)
    parser.add_argument("--output", type=Path, help="new evidence/worktree directory (must not exist)")
    parser.add_argument("--allow-network", action="store_true", help="permit Cargo dependency retrieval")
    parser.add_argument("--jobs", type=int, default=1)
    args = parser.parse_args()
    require(os.name == "nt", "Run on Windows with the pinned x64 MSVC toolchain")
    require(1 <= args.jobs <= 8, "jobs must be between 1 and 8")
    require((ENGINE / "Cargo.toml").is_file(), "urn-engine must be a sibling checkout")
    require("host: " + TARGET in capture(["rustc", "-vV"], ROOT).splitlines(),
            "Use x64 MSVC Rust")
    require(not os.environ.get("CARGO_BUILD_TARGET") or os.environ["CARGO_BUILD_TARGET"] == TARGET,
            "Unexpected CARGO_BUILD_TARGET")
    require(os.environ.get("MOZJS_ARCHIVE") and os.environ.get("LIBCLANG_PATH"),
            "Dot-source urn-engine/scripts/enter-windows-dev.ps1 first")

    checkout = args.servo_checkout.resolve(strict=True)
    lock = tomllib.loads((ROOT / "engine.lock").read_text(encoding="utf-8"))
    require(subprocess.run(["git", "merge-base", "--is-ancestor", lock["minimum_revision"], "HEAD"],
                           cwd=ENGINE).returncode == 0, "engine.lock minimum revision not present")
    require(capture(["git", "rev-parse", PIN + "^{commit}"], checkout) == PIN,
            "Pinned Servo commit is not available in the supplied checkout")
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")
    output = (args.output or ROOT / "target/step1-evidence" / stamp).resolve()
    output.mkdir(parents=True, exist_ok=False)
    source = output / "servo"
    config = output / "servo.toml"
    python = sys.executable
    report = {
        "browser_commit": capture(["git", "rev-parse", "HEAD"], ROOT),
        "engine_commit": capture(["git", "rev-parse", "HEAD"], ENGINE),
        "browser_dirty": bool(capture(["git", "status", "--porcelain"], ROOT)),
        "engine_dirty": bool(capture(["git", "status", "--porcelain"], ENGINE)),
        "servo_commit": PIN,
        "status": "incomplete",
        "checks": [],
    }
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(Path(env.get("CARGO_TARGET_DIR", str(ENGINE / "target"))).resolve())
    env["CARGO_BUILD_JOBS"] = str(args.jobs)
    common = ["--config", str(config)]
    if not args.allow_network:
        common.append("--offline")
    slint = ["--manifest-path", str(FRONTEND / "Cargo.toml"), "--features", "integrated-browser-services"]
    engine = ["--manifest-path", str(ENGINE / "Cargo.toml"), "--features", "owned-download,url-session-restore"]
    jobs = ["-j", str(args.jobs)]

    def step(name, cmd, cwd=ROOT, json_lines=False):
        result = logged(cmd, cwd, output / (name + ".log"), env, json_lines)
        report["checks"].append(name)
        return result

    try:
        for name, script in [
            ("patch-installer-tests", ENGINE / "scripts/apply-candidate.py"),
            ("cargo-graph-tests", ENGINE / "scripts/candidate-cargo.py"),
            ("attachment-installer-tests", ENGINE / "upstream/patches/original-fetch-stream/apply.py"),
            ("fixture-tests", FRONTEND / "fixtures/server.py"),
        ]:
            step(name, [python, str(script), "--self-test"])
        step("servo-worktree", ["git", "-c", "core.autocrlf=false", "worktree", "add", "--detach", str(source), PIN], checkout)
        patcher = str(ENGINE / "scripts/apply-candidate.py")
        step("patch-preflight", [python, patcher, "--source", str(source)])
        step("patch-apply", [python, patcher, "--source", str(source), "--apply"])
        graph = str(ENGINE / "scripts/candidate-cargo.py")
        step("graph-config", [python, graph, "--source", str(source), "--config", str(config)])
        for name, options, cwd in [("frontend", slint, ROOT), ("engine", engine, ENGINE)]:
            data = output / (name + "-metadata.json")
            metadata(["cargo", "metadata", "--format-version", "1", "--filter-platform", TARGET,
                      *options, *common], cwd, data, env)
            step(name + "-graph", [python, graph, "--source", str(source), "--metadata", str(data),
                                   "--frontend-without-devtools"])
        artifacts = step("frontend-build", ["cargo", "build", *slint, "-p", "urn-slint",
                    *common, *jobs, "--message-format=json-render-diagnostics"], json_lines=True)
        exe, angle = resolve_build_artifacts(artifacts)
        env["PATH"] = str(angle) + os.pathsep + env.get("PATH", "")
        step("controller-tests", ["cargo", "test", "--manifest-path", str(FRONTEND / "Cargo.toml"),
                                  "-p", "talaria-core", *common, *jobs])
        step("frontend-tests", ["cargo", "test", *slint, "-p", "urn-slint", *common, *jobs,
                                "--", "--test-threads=1"])
        step("actual-engine-services", ["cargo", "test", *engine, "-p", "urn-engine",
             "--test", "integrated_browser_services", *common, *jobs, "--", "--test-threads=1"], ENGINE)
        report.update(status="automated-checks-passed", executable=str(exe), angle_dir=str(angle),
                      executable_sha256=sha256(exe), interactive_acceptance="not executed")
        print("Automated checks passed; interactive Windows acceptance remains required.")
        print(f"Executable: {exe}\nANGLE: {angle}\nEvidence: {output}")
    except Exception as exc:
        report.update(status="failed", error=str(exc))
        raise
    finally:
        (output / "report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        print(f"Evidence directory: {output}", flush=True)


if __name__ == "__main__":
    main()
