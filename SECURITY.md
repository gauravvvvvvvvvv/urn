# URN browser preview security scope

URN is an experimental native browser embedding Servo 0.8.0. Do **not** use this preview for untrusted sites, credentials, financial transactions, or sensitive browsing. Actual OS-enforced renderer token confinement is not established; the IPC process registry is not an authenticated per-handle broker. The default engine uses temporary storage and denies permission requests and popups.

The build helper requires the local patched Servo networking, constellation, and ipc-channel sources. It does not install patches, bypass certificate validation, use GitHub Actions, or certify the source checkout's local modifications. Re-run the engine's consolidated acceptance suite before using the preview.

URL session storage is off by default. Setting URN_SESSION_FILE opts into storing full eligible HTTP/HTTPS URLs, including paths, queries and fragments, plus tab selection in plaintext at the chosen local path. Do not point it at an important unrelated file; the browser replaces it as a session snapshot. The OS writer lock is per chosen path, not an adversarial filesystem security boundary. The feature does not persist cookies, credentials, form contents, browsing history stacks or a separate private profile. Use an empty dedicated directory for controlled testing.

Search only sends the text after an explicit question-mark prefix to DuckDuckGo; ordinary address input is not silently sent as a search query. Optional filter lists are explicitly supplied locally via URN_ADBLOCK_FILTERS; no list is automatically downloaded.

Report vulnerabilities privately via the repository's security reporting controls where available. Do not include real browsing records or secrets.

URN_LIBRARY_FILE independently opts into plaintext storage of full recent-page and bookmark URLs and titles. Clearing recent pages removes them from the next library snapshot, not all possible filesystem backups or engine storage. The preview does not implement secure erasure or complete private browsing. The download file-sink primitive is test-only until real network integration and OS quarantine are implemented.
