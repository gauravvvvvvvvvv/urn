// SPDX-License-Identifier: MPL-2.0
//! Host-owned receiver for an approved ORIGINAL response stream.
//! Not connected to Servo until the upstream response routing is implemented.
use crate::download_sink::DownloadSink;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

const MAX_ACTIVE: usize = 4;
const MAX_CHUNK: usize = 64 * 1024;

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

#[derive(Default)]
pub struct DownloadReceiver {
    last_id: u64,
    active: BTreeMap<u64, DownloadSink>,
}

impl DownloadReceiver {
    /// IDs come from a trusted host allocator and are never reused. Length,
    /// if present, must describe actual decoded bytes, not compressed wire length.
    /// Approval must be obtained from native host UI, not renderer messages.
    pub fn approve(
        &mut self,
        id: u64,
        directory: &Path,
        filename: &str,
        status: u16,
        decoded_length: Option<u64>,
        limit: u64,
        approved: bool,
    ) -> io::Result<()> {
        if !approved
            || id == 0
            || id <= self.last_id
            || self.active.len() >= MAX_ACTIVE
            || !(200..300).contains(&status)
            || status == 206
        {
            return Err(invalid("invalid or unapproved original response"));
        }
        let sink = DownloadSink::new(directory, filename, limit, decoded_length)?;
        self.last_id = id;
        self.active.insert(id, sink);
        Ok(())
    }

    /// Protocol failure drops the corresponding staged file immediately.
    pub fn chunk(&mut self, id: u64, offset: u64, bytes: &[u8]) -> io::Result<()> {
        let result = {
            let sink = self
                .active
                .get_mut(&id)
                .ok_or_else(|| invalid("unknown download stream"))?;
            if offset != sink.received() || bytes.is_empty() || bytes.len() > MAX_CHUNK {
                Err(invalid("invalid chunk sequence or length"))
            } else {
                sink.append(bytes)
            }
        };
        if result.is_err() {
            self.active.remove(&id);
        }
        result
    }

    pub fn cancel(&mut self, id: u64) -> bool {
        self.active.remove(&id).is_some()
    }

    /// A network error, truncation or mismatched final byte count cannot publish.
    /// The caller must supply EOF from the trusted network task, not content.
    pub fn finish(&mut self, id: u64, received: u64, network_ok: bool) -> io::Result<PathBuf> {
        self.finish_with(id, received, network_ok, |sink| {
            #[cfg(windows)]
            {
                sink.finish_quarantined()
            }
            #[cfg(not(windows))]
            {
                let _ = sink;
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "download quarantine requires Windows",
                ))
            }
        })
    }

    fn finish_with(
        &mut self,
        id: u64,
        received: u64,
        network_ok: bool,
        publish: impl FnOnce(DownloadSink) -> io::Result<PathBuf>,
    ) -> io::Result<PathBuf> {
        let sink = self
            .active
            .remove(&id)
            .ok_or_else(|| invalid("unknown download stream"))?;
        if !network_ok || sink.received() != received {
            return Err(invalid("failed or incomplete response stream"));
        }
        publish(sink)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Root(PathBuf);
    impl Root {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "urn-stream-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn ordered_response_chunks_and_eof() {
        let root = Root::new();
        let mut r = DownloadReceiver::default();
        assert!(
            r.approve(1, &root.0, "bad", 200, Some(4), 8, false)
                .is_err()
        );
        r.approve(1, &root.0, "a.bin", 200, Some(4), 8, true)
            .unwrap();
        r.chunk(1, 0, b"ab").unwrap();
        r.chunk(1, 2, b"cd").unwrap();
        assert!(!root.0.join("a.bin").exists());
        let path = r.finish_with(1, 4, true, DownloadSink::finish).unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"abcd");
        assert!(r.approve(1, &root.0, "reuse", 200, None, 8, true).is_err());
        assert!(r.chunk(1, 4, b"x").is_err());
    }

    #[test]
    fn rejects_reordering_truncation_and_cancel() {
        let root = Root::new();
        let mut r = DownloadReceiver::default();
        r.approve(1, &root.0, "offset", 200, None, 8, true).unwrap();
        assert!(r.chunk(1, 1, b"x").is_err());
        assert!(!r.cancel(1));
        r.approve(2, &root.0, "truncated", 200, Some(4), 8, true)
            .unwrap();
        r.chunk(2, 0, b"x").unwrap();
        assert!(r.finish_with(2, 1, true, DownloadSink::finish).is_err());
        r.approve(3, &root.0, "failed", 200, None, 8, true).unwrap();
        assert!(
            r.finish_with(3, 0, false, |_| panic!("must not publish"))
                .is_err()
        );
        r.approve(4, &root.0, "cancelled", 200, None, 8, true)
            .unwrap();
        assert!(r.cancel(4));
        assert_eq!(std::fs::read_dir(&root.0).unwrap().count(), 0);
    }
}
