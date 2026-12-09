// SPDX-License-Identifier: MPL-2.0
//! Trusted host-side worker for the experimental Servo original-fetch mirror.
//! Never call from the UI thread. No network refetch or page-provided path.
use crate::download_receiver::DownloadReceiver;
use servo_net::urn_original_stream::Message;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// A trusted caller has already approved the request and selected its local
/// destination. This is not itself the navigation consent implementation.
/// A channel disconnect, timeout, duplicate header or invalid chunk cancels
/// the staged file. Only the original target's validated EOF may publish.
pub fn receive(
    channel: Receiver<Message>,
    id: u64,
    directory: &Path,
    name: &str,
    limit: u64,
    timeout: Duration,
    approved: bool,
) -> io::Result<PathBuf> {
    if !approved || timeout.is_zero() || timeout > Duration::from_secs(3600) {
        return Err(invalid("unapproved stream or invalid deadline"));
    }
    let deadline = Instant::now().checked_add(timeout).ok_or_else(|| invalid("invalid deadline"))?;
    let mut receiver = DownloadReceiver::default();
    let mut started = false;
    let result = (|| loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "download deadline exceeded"));
        }
        match channel.recv_timeout(remaining) {
            Ok(Message::Headers { status }) if !started => {
                // No assumption about compressed Content-Length.
                receiver.approve(id, directory, name, status, None, limit, true)?;
                started = true;
            }
            Ok(Message::Chunk { offset, bytes }) if started => {
                receiver.chunk(id, offset, &bytes)?;
            }
            Ok(Message::End { received }) if started => {
                return receiver.finish(id, received, true);
            }
            Ok(_) => return Err(invalid("out-of-order original response event")),
            Err(RecvTimeoutError::Timeout) => return Err(io::Error::new(io::ErrorKind::TimedOut, "original response timed out")),
            Err(RecvTimeoutError::Disconnected) => return Err(invalid("original response ended without validated EOF")),
        }
    })();
    if result.is_err() { receiver.cancel(id); }
    result
}


#[cfg(feature = "owned-download")]
pub fn receive_owned(
    owned: servo_net::urn_original_stream::OwnedDownload,
    id: u64, directory: &Path, name: &str, limit: u64, timeout: Duration,
) -> io::Result<PathBuf> {
    if timeout.is_zero() || timeout > Duration::from_secs(3600) {
        return Err(invalid("invalid download deadline"));
    }
    let deadline = Instant::now().checked_add(timeout).ok_or_else(|| invalid("invalid deadline"))?;
    let cancel = owned.cancellation();
    let mut receiver = DownloadReceiver::default();
    let mut started = false;
    let mut count = 0u64;
    let result = (|| loop {
        if cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "download cancelled"));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "download deadline exceeded"));
        }
        match owned.recv_timeout(remaining.min(Duration::from_millis(100))) {
            Ok(Message::Headers { status: 200 }) if !started => {
                receiver.approve(id, directory, name, 200, None, limit, true)?;
                started = true;
            },
            Ok(Message::Chunk { offset, bytes }) if started => {
                if cancel.is_cancelled() { return Err(invalid("download cancelled")); }
                receiver.chunk(id, offset, &bytes)?;
                count = count.checked_add(bytes.len() as u64).ok_or_else(|| invalid("byte count overflow"))?;
            },
            Ok(Message::End { received }) if started && received == count => {
                if Instant::now() >= deadline || !owned.begin_publish() {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "download cancelled or expired before publication"));
                }
                return receiver.finish(id, received, true);
            },
            Ok(_) => return Err(invalid("invalid owned response sequence")),
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err(invalid("owned response ended without validated EOF")),
        }
    })();
    if result.is_err() {
        cancel.cancel();
        receiver.cancel(id);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;
    struct Root(PathBuf);
    impl Root {
        fn new() -> Self {
            let path=std::env::temp_dir().join(format!("urn-original-{}-{}",std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
            std::fs::create_dir(&path).unwrap(); Self(path)
        }
    }
    impl Drop for Root { fn drop(&mut self) { let _=std::fs::remove_dir_all(&self.0); } }

    #[test]
    fn validated_eof_publishes_original_bytes_with_zone_marker() {
        let root=Root::new(); let (tx,rx)=sync_channel(8);
        tx.send(Message::Headers { status:200 }).unwrap();
        tx.send(Message::Chunk { offset:0,bytes:Vec::from(b"first".as_slice()).into() }).unwrap();
        tx.send(Message::Chunk { offset:5,bytes:Vec::from(b"last".as_slice()).into() }).unwrap();
        tx.send(Message::End { received:9 }).unwrap();
        drop(tx);
        let path=receive(rx,1,&root.0,"attachment.bin",64,Duration::from_secs(2),true).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(),b"firstlast");
        let mut zone=path.as_os_str().to_os_string(); zone.push(":Zone.Identifier");
        assert_eq!(std::fs::read(PathBuf::from(zone)).unwrap(),b"[ZoneTransfer]\r\nZoneId=3\r\n");
    }

    #[test]
    fn incomplete_and_malformed_streams_never_publish() {
        let root=Root::new();
        for variant in 0..3 {
            let (tx,rx)=sync_channel(8);
            tx.send(Message::Headers {status:200}).unwrap();
            tx.send(Message::Chunk {offset:if variant==1 {1} else {0},bytes:Vec::from(b"partial".as_slice()).into()}).unwrap();
            if variant==1 {tx.send(Message::End {received:7}).unwrap();}
            if variant==2 {tx.send(Message::Headers {status:200}).unwrap();}
            drop(tx);
            assert!(receive(rx,1,&root.0,"attachment.bin",64,Duration::from_secs(2),true).is_err());
            assert_eq!(std::fs::read_dir(&root.0).unwrap().count(),0);
        }
    }
}
