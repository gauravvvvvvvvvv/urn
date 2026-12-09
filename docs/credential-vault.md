# Isolated Credential Manager experiment

This branch contains test-only host code. It does not capture passwords, enumerate other applications' credentials, expose a renderer IPC endpoint, or inject passwords into web pages.

The adapter uses the existing Windows Credential Manager API: [CredWriteW](https://learn.microsoft.com/windows/win32/api/wincred/nf-wincred-credwritew), [CredReadW](https://learn.microsoft.com/windows/win32/api/wincred/nf-wincred-credreadw), [CREDENTIALW](https://learn.microsoft.com/windows/win32/api/wincred/ns-wincred-credentialw), and [windows-sys 0.61.2](https://docs.rs/windows-sys/0.61.2/windows_sys/Win32/Security/Credentials/). The namespace is a trusted host-selected identifier and the key includes the exact HTTPS origin. The current prototype supports one account per origin. The public retrieval consumes a fresh document-identity grant; the grant checks current page and form origin, top-level status and expiry. Password data has no Debug or Clone and its own allocation is cleared on drop (best effort, not a dump/paging guarantee).

Windows Credential Manager protects storage, not a hostile process with the same user's privileges. Do not connect this to an unsandboxed renderer or store personal credentials in a preview. Trusted committed-document identity, explicit user consent UI, multiple accounts, safe password input, real autofill integration, cross-frame policies, origin validation at dispatch, token/IPC confinement and independent security review remain prerequisites.

Run in the browser's existing compiler shell with the original local engine overrides:

```powershell
cargo test -p urn-browser --locked credential_vault -- --nocapture
cargo test -p urn-browser --locked synthetic_os_vault_roundtrip -- --ignored --nocapture
```

The first command exercises exact-origin and document-generation rules. The second deliberately creates a uniquely named, session-only **synthetic** credential, checks retrieval via a grant, deletes it, and checks absence. If local Cargo metadata requires lock reconciliation for the new Windows feature, inspect the delta before retrying. No actual test has been run on Windows in the remote session.
