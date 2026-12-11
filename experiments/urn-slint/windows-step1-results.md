# Step 1 Windows integration results

Tested locally on Windows x64 with Rust and Cargo 1.99.1, Windows SDK
10.0.26100.0, Python 3.11.9, and Servo
`4e136d8ef31b7c4748fbfac606ca463f3efd7537`. The verified build used
`integrated-browser-services`, the reviewed patched Cargo graph, and packaged
ANGLE libraries. The executable opened a native Slint window and ran real Servo
child processes. The supplied profile and server state were synthetic.

## Automated checks

| Check | Result |
| --- | --- |
| Reviewed Servo source verification | 38 source files |
| Python installers and graph checks | 4 combined patch, 4 Cargo graph, 2 original-fetch installer tests passed |
| Python HTTP fixture | 5 tests passed |
| Talaria controller | 62 tests passed |
| Slint frontend | 32 tests passed |
| Integrated Servo services | 1 test passed |

The integrated regression emitted:

```text
URN_ENGINE_CONTEXT_MENU_DISMISS_AND_BACK=PASS
URN_ENGINE_TRUNCATED_ATTACHMENT_RECOVERY=PASS
URN_INTEGRATED_BROWSER_SERVICES=PASS
```

## Native acceptance

| Feature | Observed behavior |
| --- | --- |
| Original authenticated attachment | The physical page link made one authenticated request. Native Save As wrote the exact 25-byte payload and an NTFS `Zone.Identifier` with `ZoneId=3`. |
| Cancellation and truncation | The slow transfer displayed its received bytes before cancellation. The truncated transfer reported failure. Neither published a file. The rendered page stayed in place and could subsequently navigate to the authentication fixture. |
| Larger fixture attachments | The 32 MiB download produced the exact 33,554,432-byte payload and zone marker. The over-limit fixture failed without publishing a file. Each route received one request. |
| Download records | Saved, cancelled and failed records remained visible after a clean restart. |
| History and omnibox | Completed visits survived restart. A unique paused visit reached the server without adding a history record. Clear removed history entries while preserving the bookmark. The omnibox offered an open-tab suggestion and removed the cleared visit suggestion. A subsequent visit was recorded after resuming. |
| Bookmarks, pinned tabs and lazy restoration | A bookmark opened the expected page. Pinning moved the tab ahead of an unpinned tab, and ordering and selection survived restart. The background tab made no request until selected. |
| Restored navigation | The selected history entry loaded on startup. The forward entry first requested its page when Forward was clicked. The native Back action returned the actual rendered view to the previous page. |
| Native context menu | At 125% Windows display scaling in vertical-tab mode, right-click opened the native menu with enabled and disabled items and a separator. Selecting Back navigated the rendered view. The Servo regression also verified dismissal and single-use action IDs. |

## Download follow-up

The current build permits three independent direct jobs alongside one original
website attachment. An interrupted direct job can continue once with a strong
ETag and an exact remaining range. The original attachment path keeps using
the website's response. The 64 MiB per-transfer bound remains in effect.

The real Servo regression checked strong-validator continuation and rejected a
changed ETag, an incorrect range, an ignored range, weak validators, and a
second interruption. The Windows sink regression exercised independent
cancellation and verified the exact resumed file and its NTFS zone marker.
In the borrowed-UI Windows build, the toolbar button opened Downloads and the
native Save As dialog accepted two distinct destinations. Both jobs showed
live byte counts at once. Cancelling the first removed its partial file and
the second continued to 8,388,608 bytes, matching the fixture byte-for-byte
with `ZoneId=3`.

The interrupted direct fixture logged HTTP 200 followed by HTTP 206. The
fixture only serves the continuation for the expected offset, `If-Range`,
and identity encoding. The browser saved all 94,208 expected bytes and
preserved the same Windows zone marker. A subsequent run with a changed
ETag reached the 206 response but published no file. Closing native Save As
with Cancel before approval produced zero matching requests. The acceptance
directory contained no leftover partial files.

Direct transfers omit authentication and reject redirects. Resume after a
browser restart, multiple simultaneous website attachments, other DPI settings
and long-running resource behavior remain open. Real renderer isolation remains
unverified and navigation remains restricted to literal loopback fixtures.
