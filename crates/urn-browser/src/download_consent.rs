// SPDX-License-Identifier: MPL-2.0
//! Native Save As boundary for trusted host code. No renderer IPC entry point.
//! This is an experimental component, not automatic attachment interception.
use crate::download_sink::validate_filename;
use std::os::windows::ffi::OsStringExt;
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use urn_engine::Url;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetSaveFileNameW, OFN_EXPLORER, OFN_HIDEREADONLY, OFN_NOCHANGEDIR,
    OFN_NODEREFERENCELINKS, OFN_NOREADONLYRETURN, OFN_NOTESTFILECREATE, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};

/// Non-cloneable destination selected by the native user. A caller must
/// still authenticate the navigation request and obtain a one-shot grant.
pub(crate) struct Destination {
    directory: PathBuf,
    name: String,
    source: Url,
}
impl Destination {
    pub(crate) fn source(&self) -> &Url {
        &self.source
    }
    pub(crate) fn into_parts(self) -> (PathBuf, String) {
        (self.directory, self.name)
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn validate_source(source: &Url) -> io::Result<()> {
    if !matches!(source.scheme(), "http" | "https")
        || source.host().is_none()
        || !source.username().is_empty()
        || source.password().is_some()
        || source.fragment().is_some()
    {
        return Err(invalid("Unapproved attachment source"));
    }
    Ok(())
}

fn destination(path: &Path, source: Url) -> io::Result<Destination> {
    use std::os::windows::fs::MetadataExt;
    use std::path::{Component, Prefix};
    validate_source(&source)?;
    // Restrict this first experiment to normal local drive paths, not UNC,
    // device namespaces, drive-relative paths, or traversal.
    if !path.is_absolute()
        || !matches!(path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return Err(invalid("Select a normal local drive path"));
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| invalid("Unsupported destination filename"))?
        .to_owned();
    validate_filename(&name)?;
    let directory = path
        .parent()
        .ok_or_else(|| invalid("Missing destination directory"))?;
    // Preflight only: trusted local filesystem required, no hostile-local
    // process race protection. The sink independently refuses overwrite.
    for ancestor in directory.ancestors() {
        let info = fs::symlink_metadata(ancestor)?;
        if !info.is_dir() || info.file_attributes() & 0x400 != 0 {
            return Err(invalid("Destination directory contains an alias"));
        }
    }
    match fs::symlink_metadata(path) {
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Choose a new filename",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    Ok(Destination {
        directory: directory.to_owned(),
        name,
        source,
    })
}

/// Call on the owning native UI thread, using a live top-level HWND.
/// The title displays only the canonical source origin; the suggested
/// name is fixed so a remote header cannot spoof the file picker.
/// No file is opened, created, replaced or launched by this dialog.
/// Cancellation returns None and must not register a fetch.
pub(crate) fn choose(owner: HWND, source: &Url) -> io::Result<Option<Destination>> {
    validate_source(source)?;
    if owner.is_null() {
        return Err(invalid("Missing native dialog owner"));
    }
    let origin = source.origin().ascii_serialization();
    if origin.len() > 512 {
        return Err(invalid("Origin too long"));
    }
    let title: Vec<u16> = format!("URN — Save attachment from {origin} (new file only)")
        .encode_utf16()
        .chain([0])
        .collect();
    let filter: Vec<u16> = "All files\0*.*\0\0".encode_utf16().collect();
    let mut filename = vec![0u16; 32768];
    for (dst, unit) in filename.iter_mut().zip("attachment.bin".encode_utf16()) {
        *dst = unit;
    }
    let mut request: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    request.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    request.hwndOwner = owner;
    request.lpstrFilter = filter.as_ptr();
    request.nFilterIndex = 1;
    request.lpstrFile = filename.as_mut_ptr();
    request.nMaxFile = filename.len() as u32;
    request.lpstrTitle = title.as_ptr();
    request.Flags = OFN_EXPLORER
        | OFN_NOCHANGEDIR
        | OFN_NODEREFERENCELINKS
        | OFN_NOTESTFILECREATE
        | OFN_PATHMUSTEXIST
        | OFN_NOREADONLYRETURN
        | OFN_HIDEREADONLY;
    if unsafe { GetSaveFileNameW(&mut request) } == 0 {
        let code = unsafe { CommDlgExtendedError() };
        return if code == 0 {
            Ok(None)
        } else {
            Err(io::Error::other(format!(
                "Save As dialog failed ({code:#x})"
            )))
        };
    }
    let len = filename
        .iter()
        .position(|c| *c == 0)
        .ok_or_else(|| invalid("Unterminated filename"))?;
    let path = PathBuf::from(std::ffi::OsString::from_wide(&filename[..len]));
    destination(&path, source.clone()).map(Some)
}

/// Native UI-thread orchestration for an already identified trusted request.
/// The closure must bind request ID and pipeline in the original-fetch grant
/// service; it must not initiate a second HTTP request. The normal navigation
/// service has not yet been connected to this entry point.
///
/// Retain the returned JoinHandle until completion. A single host-owned job
/// should be permitted at a time by the eventual caller.
pub(crate) fn approve_and_start(
    owner: HWND,
    source: &Url,
    id: u64,
    limit: u64,
    register: impl FnOnce(
        &Url,
        u64,
    ) -> io::Result<
        std::sync::mpsc::Receiver<servo_net::urn_original_stream::Message>,
    >,
    revoke: impl FnOnce(),
) -> io::Result<Option<std::thread::JoinHandle<io::Result<PathBuf>>>> {
    if id == 0 || limit == 0 || limit > 8 * 1024 * 1024 * 1024 {
        return Err(invalid("Invalid attachment job"));
    }
    let Some(selected) = choose(owner, source)? else {
        return Ok(None);
    };
    let channel = register(selected.source(), limit)?;
    let (directory, name) = selected.into_parts();
    match std::thread::Builder::new()
        .name("URNDownload".into())
        .spawn(move || {
            crate::original_fetch_consumer::receive(
                channel,
                id,
                &directory,
                &name,
                limit,
                std::time::Duration::from_secs(600),
                true,
            )
        }) {
        Ok(worker) => Ok(Some(worker)),
        Err(error) => {
            revoke();
            Err(error)
        }
    }
}

#[cfg(feature = "owned-download")]
pub(crate) enum DownloadOutcome {
    Saved,
    Cancelled,
    Failed,
}

#[cfg(feature = "owned-download")]
enum JobCancellation {
    Network(servo_net::urn_original_stream::DownloadCancellation),
    Buffered(std::sync::Arc<std::sync::atomic::AtomicU8>),
}
#[cfg(feature = "owned-download")]
impl JobCancellation {
    fn cancel(&self) -> bool {
        use std::sync::atomic::Ordering;
        match self {
            Self::Network(cancel) => cancel.cancel(),
            Self::Buffered(state) => state.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_ok(),
        }
    }
}

#[cfg(feature = "owned-download")]
pub(crate) struct DownloadJob {
    cancel: JobCancellation,
    worker: Option<std::thread::JoinHandle<()>>,
    requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
    filename: String,
}
#[cfg(feature = "owned-download")]
impl DownloadJob {
    pub(crate) fn filename(&self) -> &str { &self.filename }

    pub(crate) fn cancel(&self) -> bool {
        self.requested
            .store(true, std::sync::atomic::Ordering::Release);
        self.cancel.cancel()
    }
}
#[cfg(feature = "owned-download")]
impl Drop for DownloadJob {
    fn drop(&mut self) {
        self.cancel.cancel();
        // No detached writer on normal host shutdown. Cancellation is
        // polled within 100ms unless an OS file operation is in progress.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(feature = "owned-download")]
pub(crate) fn start_direct_job(
    owner: HWND,
    source: &Url,
    engine: &mut dyn urn_engine::Session,
    done: impl FnOnce(DownloadOutcome) + Send + 'static,
) -> io::Result<Option<DownloadJob>> {
    start_direct_job_reporting(owner, source, engine, |_| {}, move |report| {
        done(match report {
            DownloadReport::Saved(_) => DownloadOutcome::Saved,
            DownloadReport::Cancelled => DownloadOutcome::Cancelled,
            DownloadReport::Failed => DownloadOutcome::Failed,
        });
    })
}

#[cfg(feature = "owned-download")]
pub(crate) enum DownloadReport {
    Saved(PathBuf),
    Cancelled,
    Failed,
}

#[cfg(feature = "owned-download")]
pub(crate) fn start_direct_job_reporting(
    owner: HWND,
    source: &Url,
    engine: &mut dyn urn_engine::Session,
    progress: impl FnMut(u64) + Send + 'static,
    done: impl FnOnce(DownloadReport) + Send + 'static,
) -> io::Result<Option<DownloadJob>> {
    const LIMIT: u64 = 64 * 1024 * 1024;
    let Some(selected) = choose(owner, source)? else {
        return Ok(None);
    };
    let owned = engine
        .start_direct_attachment(selected.source(), LIMIT, true)
        .map_err(io::Error::other)?;
    let cancel = owned.cancellation();
    let requested = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let worker_requested = requested.clone();
    let (directory, name) = selected.into_parts();
    let filename = name.clone();
    let worker = std::thread::Builder::new()
        .name("URNDirectDownload".into())
        .spawn(move || {
            let outcome = match crate::original_fetch_consumer::receive_owned_with_progress(
                owned,
                1,
                &directory,
                &name,
                LIMIT,
                std::time::Duration::from_secs(600),
                progress,
            ) {
                Ok(path) => DownloadReport::Saved(path),
                Err(_) if worker_requested.load(std::sync::atomic::Ordering::Acquire) => {
                    DownloadReport::Cancelled
                }
                Err(_) => DownloadReport::Failed,
            };
            done(outcome);
        })?;
    Ok(Some(DownloadJob {
        cancel: JobCancellation::Network(cancel),
        worker: Some(worker),
        requested,
        filename,
    }))
}

/// Save a completed, bounded original navigation response. No new fetch is
/// issued. The native destination is selected before the first disk write.
#[cfg(feature = "owned-download")]
pub(crate) fn start_buffered_job_reporting(
    owner: HWND,
    source: &Url,
    bytes: Vec<u8>,
    mut progress: impl FnMut(u64) + Send + 'static,
    done: impl FnOnce(DownloadReport) + Send + 'static,
) -> io::Result<Option<DownloadJob>> {
    use std::sync::{Arc, atomic::{AtomicBool, AtomicU8, Ordering}};
    const LIMIT: u64 = 64 * 1024 * 1024;
    if bytes.len() as u64 > LIMIT { return Err(invalid("Attachment exceeds preview limit")); }
    let Some(selected) = choose(owner, source)? else { return Ok(None); };
    let (directory, name) = selected.into_parts();
    let filename = name.clone();
    let state = Arc::new(AtomicU8::new(0)); // live, cancelled, publishing
    let worker_state = state.clone();
    let requested = Arc::new(AtomicBool::new(false));
    let worker = std::thread::Builder::new().name("URNBufferedDownload".into()).spawn(move || {
        let result = (|| -> io::Result<PathBuf> {
            if worker_state.load(Ordering::Acquire) != 0 { return Err(invalid("Attachment cancelled")); }
            let mut sink = crate::download_sink::DownloadSink::new(&directory, &name, LIMIT, Some(bytes.len() as u64))?;
            for chunk in bytes.chunks(64 * 1024) {
                if worker_state.load(Ordering::Acquire) != 0 { return Err(invalid("Attachment cancelled")); }
                sink.append(chunk)?;
                progress(sink.received());
            }
            if worker_state.compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire).is_err() {
                return Err(invalid("Attachment cancelled before publication"));
            }
            sink.finish_quarantined()
        })();
        done(match result {
            Ok(path) => DownloadReport::Saved(path),
            Err(_) if worker_state.load(Ordering::Acquire) == 1 => DownloadReport::Cancelled,
            Err(_) => DownloadReport::Failed,
        });
    })?;
    Ok(Some(DownloadJob { cancel: JobCancellation::Buffered(state), worker: Some(worker), requested, filename }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_non_http_and_url_credentials() {
        for url in [
            "file:///C:/data",
            "https://user:password@example.invalid/",
            "https://example.invalid/#x",
        ] {
            assert!(validate_source(&Url::parse(url).unwrap()).is_err());
        }
        assert!(
            validate_source(&Url::parse("https://example.invalid/attachment").unwrap()).is_ok()
        );
    }

    #[test]
    fn path_and_existing_file_rejected_without_creating_anything() {
        let root = std::env::temp_dir().join(format!(
            "urn-consent-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let source = Url::parse("https://example.invalid/attachment").unwrap();
        let result = (|| {
            assert!(destination(Path::new(r"\\server\share\file"), source.clone()).is_err());
            assert!(destination(Path::new(r"C:relative.bin"), source.clone()).is_err());
            assert!(destination(&root.join("NUL.bin"), source.clone()).is_err());
            let selected = destination(&root.join("new.bin"), source.clone()).unwrap();
            assert_eq!(selected.source(), &source);
            let (directory, name) = selected.into_parts();
            assert_eq!(directory, root);
            assert_eq!(name, "new.bin");
            assert!(!root.join("new.bin").exists());
            fs::write(root.join("old.bin"), b"existing").unwrap();
            assert!(destination(&root.join("old.bin"), source.clone()).is_err());
            assert_eq!(fs::read(root.join("old.bin")).unwrap(), b"existing");
        })();
        fs::remove_dir_all(root).unwrap();
        result
    }
}
