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
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| invalid("invalid deadline"))?;
    let mut receiver = DownloadReceiver::default();
    let mut started = false;
    let result = (|| loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "download deadline exceeded",
            ));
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
            Err(RecvTimeoutError::Timeout) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "original response timed out",
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(invalid("original response ended without validated EOF"));
            }
        }
    })();
    if result.is_err() {
        receiver.cancel(id);
    }
    result
}

#[cfg(feature = "owned-download")]
pub fn receive_owned(
    owned: servo_net::urn_original_stream::OwnedDownload,
    id: u64,
    directory: &Path,
    name: &str,
    limit: u64,
    timeout: Duration,
) -> io::Result<PathBuf> {
    receive_owned_with_progress(owned, id, directory, name, limit, timeout, |_| {})
}

#[cfg(feature = "owned-download")]
pub fn receive_owned_with_progress(
    owned: servo_net::urn_original_stream::OwnedDownload,
    id: u64,
    directory: &Path,
    name: &str,
    limit: u64,
    timeout: Duration,
    mut progress: impl FnMut(u64),
) -> io::Result<PathBuf> {
    if timeout.is_zero() || timeout > Duration::from_secs(3600) {
        return Err(invalid("invalid download deadline"));
    }
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| invalid("invalid deadline"))?;
    let cancel = owned.cancellation();
    let mut receiver = DownloadReceiver::default();
    let mut started = false;
    let mut count = 0u64;
    let result = (|| loop {
        if cancel.is_cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "download cancelled",
            ));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "download deadline exceeded",
            ));
        }
        match owned.recv_timeout(remaining.min(Duration::from_millis(100))) {
            Ok(Message::Headers { status: 200 }) if !started => {
                receiver.approve(id, directory, name, 200, None, limit, true)?;
                started = true;
            }
            Ok(Message::Chunk { offset, bytes }) if started => {
                if cancel.is_cancelled() {
                    return Err(invalid("download cancelled"));
                }
                receiver.chunk(id, offset, &bytes)?;
                count = count
                    .checked_add(bytes.len() as u64)
                    .ok_or_else(|| invalid("byte count overflow"))?;
                progress(count);
            }
            Ok(Message::End { received }) if started && received == count => {
                if Instant::now() >= deadline || !owned.begin_publish() {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "download cancelled or expired before publication",
                    ));
                }
                return receiver.finish(id, received, true);
            }
            Ok(_) => return Err(invalid("invalid owned response sequence")),
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                return Err(invalid("owned response ended without validated EOF"));
            }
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
            let path = std::env::temp_dir().join(format!(
                "urn-original-{}-{}",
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

    #[cfg(feature = "owned-download")]
    #[test]
    fn owned_direct_attachment_native_engine_to_quarantined_sink() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        use urn_engine::{EngineConfig, Session, Url, Viewport, start_offscreen};

        let root = Root::new();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let cancelled_request = Arc::new(AtomicBool::new(false));
        let seen = cancelled_request.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let server_stop = stop.clone();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(30);
            let mut held_connection = None;
            while !server_stop.load(Ordering::Acquire) && Instant::now() < deadline {
                let (mut stream, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(e) => panic!("attachment fixture accept: {e}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
                let mut range = None;
                let mut validator = None;
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    assert!(!line.to_ascii_lowercase().starts_with("cookie:"));
                    assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
                    if let Some((name, value)) = line.trim_end().split_once(':') {
                        match name.to_ascii_lowercase().as_str() {
                            "range" => range = Some(value.trim().to_owned()),
                            "if-range" => validator = Some(value.trim().to_owned()),
                            _ => {}
                        }
                    }
                }
                drop(reader);
                if path == "/complete" {
                    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Disposition: attachment\r\nCache-Control: public, max-age=3600\r\nContent-Length: 9\r\nConnection: close\r\n\r\nsynthetic").unwrap();
                } else if path == "/resume" {
                    if let Some(range) = range {
                        assert_eq!(range, "bytes=9-");
                        assert_eq!(validator.as_deref(), Some("\"fixture\""));
                        stream.write_all(b"HTTP/1.1 206 Partial Content\r\nETag: \"fixture\"\r\nContent-Range: bytes 9-15/16\r\nContent-Length: 7\r\nConnection: close\r\n\r\n suffix").unwrap();
                    } else {
                        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Disposition: attachment\r\nETag: \"fixture\"\r\nContent-Length: 16\r\nConnection: close\r\n\r\nsynthetic").unwrap();
                        std::thread::sleep(Duration::from_millis(50));
                    }
                } else if path == "/cancel" {
                    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Disposition: attachment\r\nContent-Length: 4096\r\nConnection: close\r\n\r\npartial").unwrap();
                    held_connection = Some(stream);
                    seen.store(true, Ordering::Release);
                }
            }
            drop(held_connection);
        });
        let mut session = start_offscreen(
            EngineConfig::default(),
            Viewport::new(320, 240, 1.0).unwrap(),
        )
        .unwrap();
        let url = |path| Url::parse(&format!("http://127.0.0.1:{port}/{path}")).unwrap();
        assert!(
            session
                .start_direct_attachment(&url("complete"), 1024, false)
                .is_err()
        );
        let owned = session
            .start_direct_attachment(&url("complete"), 1024, true)
            .unwrap();
        let directory = root.0.clone();
        let worker = std::thread::spawn(move || {
            receive_owned(
                owned,
                1,
                &directory,
                "complete.bin",
                1024,
                Duration::from_secs(10),
            )
        });
        let deadline = Instant::now() + Duration::from_secs(15);
        while !worker.is_finished() && Instant::now() < deadline {
            session.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(worker.is_finished(), "owned attachment did not complete");
        let saved = worker.join().unwrap().unwrap();
        assert_eq!(std::fs::read(&saved).unwrap(), b"synthetic");
        let mut zone = saved.as_os_str().to_os_string();
        zone.push(":Zone.Identifier");
        assert_eq!(
            std::fs::read(PathBuf::from(zone)).unwrap(),
            b"[ZoneTransfer]\r\nZoneId=3\r\n"
        );

        let owned = session
            .start_direct_attachment(&url("cancel"), 8192, true)
            .unwrap();
        let cancel = owned.cancellation();
        let directory = root.0.clone();
        let worker = std::thread::spawn(move || {
            receive_owned(
                owned,
                2,
                &directory,
                "cancelled.bin",
                8192,
                Duration::from_secs(10),
            )
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while !cancelled_request.load(Ordering::Acquire) && Instant::now() < deadline {
            session.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            cancelled_request.load(Ordering::Acquire),
            "cancel endpoint was not reached"
        );
        let parallel = session.start_direct_attachment(&url("resume"), 1024, true).unwrap();
        let directory = root.0.clone();
        let parallel = std::thread::spawn(move || {
            receive_owned(parallel, 3, &directory, "parallel.bin", 1024, Duration::from_secs(10))
        });
        assert!(cancel.cancel());
        let deadline = Instant::now() + Duration::from_secs(2);
        while !worker.is_finished() && Instant::now() < deadline {
            session.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while !parallel.is_finished() && Instant::now() < deadline {
            session.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        stop.store(true, Ordering::Release);
        server.join().unwrap();
        assert!(
            worker.is_finished(),
            "cancel did not release receiver promptly"
        );
        assert!(worker.join().unwrap().is_err());
        assert!(parallel.is_finished(), "cancelling one transfer stopped the parallel transfer");
        let resumed = parallel.join().unwrap().unwrap();
        assert_eq!(std::fs::read(&resumed).unwrap(), b"synthetic suffix");
        let mut zone = resumed.into_os_string();
        zone.push(":Zone.Identifier");
        assert_eq!(std::fs::read(zone).unwrap(), b"[ZoneTransfer]\r\nZoneId=3\r\n");
        assert!(!root.0.join("cancelled.bin").exists());
        assert_eq!(std::fs::read_dir(&root.0).unwrap().count(), 2);
        session.shutdown();
        println!("URN_OWNED_ATTACHMENT_NATIVE_SINK=PASS");
        println!("URN_PARALLEL_ATTACHMENT_CANCEL_ISOLATED=PASS");
        println!("URN_RESUMED_ATTACHMENT_NATIVE_SINK=PASS");
    }

    #[test]
    fn validated_eof_publishes_original_bytes_with_zone_marker() {
        let root = Root::new();
        let (tx, rx) = sync_channel(8);
        tx.send(Message::Headers { status: 200 }).unwrap();
        tx.send(Message::Chunk {
            offset: 0,
            bytes: Vec::from(b"first".as_slice()).into(),
        })
        .unwrap();
        tx.send(Message::Chunk {
            offset: 5,
            bytes: Vec::from(b"last".as_slice()).into(),
        })
        .unwrap();
        tx.send(Message::End { received: 9 }).unwrap();
        drop(tx);
        let path = receive(
            rx,
            1,
            &root.0,
            "attachment.bin",
            64,
            Duration::from_secs(2),
            true,
        )
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"firstlast");
        let mut zone = path.as_os_str().to_os_string();
        zone.push(":Zone.Identifier");
        assert_eq!(
            std::fs::read(PathBuf::from(zone)).unwrap(),
            b"[ZoneTransfer]\r\nZoneId=3\r\n"
        );
    }

    #[test]
    fn incomplete_and_malformed_streams_never_publish() {
        let root = Root::new();
        for variant in 0..3 {
            let (tx, rx) = sync_channel(8);
            tx.send(Message::Headers { status: 200 }).unwrap();
            tx.send(Message::Chunk {
                offset: if variant == 1 { 1 } else { 0 },
                bytes: Vec::from(b"partial".as_slice()).into(),
            })
            .unwrap();
            if variant == 1 {
                tx.send(Message::End { received: 7 }).unwrap();
            }
            if variant == 2 {
                tx.send(Message::Headers { status: 200 }).unwrap();
            }
            drop(tx);
            assert!(
                receive(
                    rx,
                    1,
                    &root.0,
                    "attachment.bin",
                    64,
                    Duration::from_secs(2),
                    true
                )
                .is_err()
            );
            assert_eq!(std::fs::read_dir(&root.0).unwrap().count(), 0);
        }
    }
}
