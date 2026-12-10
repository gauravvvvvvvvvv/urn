# Windows release blockers

The consolidated Windows x64 package is suitable for controlled development with trusted fixtures. The staged build has a verified native rendering path and a working local installation workflow.

| Gate | Status | Evidence still required |
| --- | --- | --- |
| OS-enforced isolation for actual Servo content processes | Implemented but unverified | The AppContainer probe ran as a separate process. Inspect tokens and mitigations of actual renderer children, prove synthetic resource denial, and exercise broker allow/deny and teardown in the rendering path. |
| Broker authorization and origin-aware process allocation | Implemented but unverified | Validate per-handle ownership and lease revocation at runtime. Exercise allocation, redirects, navigation handoffs and cross-origin iframe boundaries in the live multiprocess build. Current IPC tests cover transport and handle type validation. |
| Renderer crash and cleanup | Partially working | Controlled temporary-browser crash cleanup and normal multiprocess shutdown passed. Actual content-process crash recovery and compromised-host failure paths need live coverage. |
| Dependency advisories | Failed | `RUSTSEC-2023-0071`, `RUSTSEC-2026-0459`, and `RUSTSEC-2026-0594` remain open. The gate needs reviewed remediation in a reproducible locked dependency graph. |
| Security-sensitive experimental feature workflows | Implemented but unverified | Verify same-document autofill against a synthetic vault, permission denials for sensitive web APIs, debugger cross-document rejection and disconnect recovery, safe destination handling and exactly-once owned-download callbacks. |
| Compatibility | Partially working | The web fixture found an SVG-to-Canvas failure and unsupported desktop APIs. URN still needs targeted WPT comparison, selected trusted compatibility workloads and Windows input runs. |
| Sustained operation | Partially working | Controlled multiprocess endurance passed for two minutes. Long-run memory stability, scaling and stress targets remain open. |
| Distribution | Partially working | Archive and installation hashes passed. Release signing, full license/dependency inventory and signed update acceptance remain open. |

See the [consolidation acceptance report](windows-consolidation-acceptance.md) for commands, feature classifications, and artifact identity.
