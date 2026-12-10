// SPDX-License-Identifier: MPL-2.0
//! Host-owned file sink for a future engine download stream.
//! This is not a network client or a completed browser download feature.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_TEMPORARY: AtomicU64 = AtomicU64::new(0);

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// A single Windows-safe filename, never a path. Reject instead of rewriting
/// hostile input so the UI can ask the user for a different name.
pub fn validate_filename(name: &str) -> io::Result<()> {
    if name.is_empty() || name.encode_utf16().count() > 180
        || (name.ends_with(' ') || name.ends_with('.')) || name == "." || name == ".."
        || name.chars().any(|c| c.is_control()
            || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                | '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        return Err(invalid("Unsafe download filename"));
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(*prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    }) {
        return Err(invalid("Reserved Windows device filename"));
    }
    Ok(())
}

/// Only the trusted host may create a sink after explicit destination approval.
/// The directory must exist and be trusted; a hostile local filesystem or a
/// compromised host is outside this primitive's security boundary.
pub struct DownloadSink {
    temporary: PathBuf,
    destination: PathBuf,
    file: Option<File>,
    received: u64,
    limit: u64,
    expected: Option<u64>,
    failed: bool,
}

impl DownloadSink {
    pub fn new(
        directory: &Path,
        name: &str,
        limit: u64,
        expected: Option<u64>,
    ) -> io::Result<Self> {
        validate_filename(name)?;
        if limit == 0 || expected.is_some_and(|length| length > limit) {
            return Err(invalid("Invalid download byte limit"));
        }
        let directory = fs::canonicalize(directory)?;
        if !directory.is_dir() {
            return Err(invalid("Download destination must be a directory"));
        }
        let destination = directory.join(name);
        match fs::symlink_metadata(&destination) {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Download destination exists",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let sequence = NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed);
        let temporary = directory.join(format!(
            ".urn-download-{}-{nonce}-{sequence}.part", std::process::id()
        ));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        Ok(Self {
            temporary,
            destination,
            file: Some(file),
            received: 0,
            limit,
            expected,
            failed: false,
        })
    }

    pub fn received(&self) -> u64 {
        self.received
    }

    /// Once an error occurs the stream cannot be finalized. Enforce bounds
    /// before writing, including an optional trusted response length.
    pub fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.failed {
            return Err(invalid("Download stream has failed"));
        }
        let count = self.received.checked_add(bytes.len() as u64);
        let Some(count) = count.filter(|count| {
            *count <= self.limit && self.expected.is_none_or(|expected| *count <= expected)
        }) else {
            self.failed = true;
            return Err(invalid("Download exceeds declared byte limit"));
        };
        if let Err(error) = self.file.as_mut().expect("open sink").write_all(bytes) {
            self.failed = true;
            return Err(error);
        }
        self.received = count;
        Ok(())
    }

    /// Publish only a complete, flushed file. A hard link is an atomic,
    /// no-replace operation on a supporting filesystem. If the filesystem
    /// cannot perform this operation, fail rather than using overwrite rename.
    /// The caller must also apply OS quarantine/Mark-of-the-Web before
    /// considering the file a normal browser download.
    pub fn finish(self) -> io::Result<PathBuf> {
        self.finish_with_quarantine(|_| Ok(()))
    }

    /// Mark the same staged file object before publishing its final name.
    /// The final hard link inherits the file's alternate data stream on NTFS.
    /// Fail closed if the destination cannot preserve the stream.
    #[cfg(windows)]
    pub fn finish_quarantined(self) -> io::Result<PathBuf> {
        self.finish_with_quarantine(|path| {
            let mut name = path.as_os_str().to_os_string();
            name.push(":Zone.Identifier");
            let mut zone = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(PathBuf::from(name))?;
            zone.write_all(b"[ZoneTransfer]\r\nZoneId=3\r\n")?;
            zone.sync_all()
        })
    }

    pub(crate) fn finish_with_quarantine(
        mut self,
        quarantine: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<PathBuf> {
        if self.failed
            || self
                .expected
                .is_some_and(|expected| expected != self.received)
        {
            return Err(invalid("Incomplete or failed download"));
        }
        let file = self.file.take().expect("open sink");
        file.sync_all()?;
        drop(file);
        quarantine(&self.temporary)?;
        fs::hard_link(&self.temporary, &self.destination)?;
        // Drop will make a best-effort second attempt at removing the staging name.
        let _ = fs::remove_file(&self.temporary);
        Ok(self.destination.clone())
    }
}

impl Drop for DownloadSink {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = fs::remove_file(&self.temporary);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("urn-download-test-{}-{nonce}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn rejects_windows_paths_devices_and_spoofing() {
        for name in [
            "",
            ".",
            "..",
            "../file",
            r"C:\file",
            r"\\server\share",
            "x:stream",
            "x.",
            "x ",
            "NUL.txt",
            "COM1.txt",
            "LPT².txt",
            "CONIN$",
            "x\u{202e}exe",
            "x\0",
        ] {
            assert!(validate_filename(name).is_err(), "{name:?}");
        }
        for name in [
            "file.txt",
            "archive.tar.gz",
            "Résumé.pdf",
            "report 2026.txt",
        ] {
            assert!(validate_filename(name).is_ok(), "{name:?}");
        }
    }

    #[test]
    fn publishes_complete_file_only_and_does_not_replace_existing_file() {
        let dir = Directory::new();
        let mut sink = DownloadSink::new(&dir.0, "a.txt", 10, Some(4)).unwrap();
        sink.append(b"ab").unwrap();
        assert!(!dir.0.join("a.txt").exists());
        sink.append(b"cd").unwrap();
        assert_eq!(sink.received(), 4);
        let final_path = sink.finish().unwrap();
        assert_eq!(fs::read(final_path).unwrap(), b"abcd");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);

        let mut sink = DownloadSink::new(&dir.0, "race.txt", 10, None).unwrap();
        sink.append(b"new").unwrap();
        fs::write(dir.0.join("race.txt"), b"existing").unwrap();
        assert!(sink.finish().is_err());
        assert_eq!(fs::read(dir.0.join("race.txt")).unwrap(), b"existing");
    }

    #[test]
    fn quarantine_failure_never_publishes() {
        let dir = Directory::new();
        let mut sink = DownloadSink::new(&dir.0, "marked.bin", 8, Some(2)).unwrap();
        sink.append(b"ok").unwrap();
        assert!(
            sink.finish_with_quarantine(|_| Err(io::Error::other("quarantine failed")))
                .is_err()
        );
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn windows_quarantine_survives_publication() {
        let dir = Directory::new();
        let mut sink = DownloadSink::new(&dir.0, "marked.bin", 8, Some(2)).unwrap();
        sink.append(b"ok").unwrap();
        let path = sink.finish_quarantined().unwrap();
        let mut stream = path.as_os_str().to_os_string();
        stream.push(":Zone.Identifier");
        assert_eq!(
            fs::read(PathBuf::from(stream)).unwrap(),
            b"[ZoneTransfer]\r\nZoneId=3\r\n"
        );
    }

    #[test]
    fn cleans_failed_and_cancelled_partial_downloads() {
        let dir = Directory::new();
        {
            let mut sink = DownloadSink::new(&dir.0, "cancel.txt", 8, None).unwrap();
            sink.append(b"abc").unwrap();
        }
        let mut sink = DownloadSink::new(&dir.0, "overflow.txt", 3, None).unwrap();
        assert!(sink.append(b"four").is_err());
        assert!(sink.append(b"ok").is_err());
        assert!(sink.finish().is_err());
        let mut sink = DownloadSink::new(&dir.0, "short.txt", 8, Some(4)).unwrap();
        sink.append(b"ab").unwrap();
        assert!(sink.finish().is_err());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }
}
