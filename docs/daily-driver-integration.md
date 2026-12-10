# Daily-driver integration experiment

Based on the Windows-tested codex/local-consolidation branches. Companion engine: engineering/daily-driver-integration at 114ded89be35602abe7191b45ca4da62a2c4c716. The feature-expanded lockfile must be reconciled and reviewed on Windows. This is not a verified daily-driver release.

Keep the working baseline intact and prepare a separate sibling engine/browser checkout with the guarded engine installers. Follow the engine's optional-web-features guide for the pinned MSVC GStreamer SDK and pkg-config.

```powershell
python scripts/build-preview.py --webgl --allow-network --refresh-lock --test
python scripts/build-preview.py --webgl --webgpu --media-gstreamer --gst-root <trusted-sdk> --gst-servo-checkout <pinned-upstream-checkout> --allow-network --refresh-lock --test
```

Use actual paths. Review both lockfile diffs and repeat locked offline. Serve the companion engine's tests/fixtures/media-graphics.html over loopback and require actual readback and playback. Review the legacy GStreamer runtime's security and licenses before distribution. Rerun all native and web-platform acceptance tests.

The engine's actual-renderer confinement gate requires host-only resource denials and real rendered pixels. It is expected to fail on the currently unconfined launcher. Never weaken the gate or treat the standalone AppContainer probe as actual renderer confinement. Use trusted local fixtures only.

The engine enables the upstream IndexedDB preference in persistent-profile builds and WebGL2/WebGPU preferences in their respective feature builds. Run a persistent-profile build with a synthetic dedicated profile directory and the profile_persistence engine test. No runtime result is claimed by these commits.

Development work continues on this branch; preserve the Windows-tested baseline until all release gates pass.
