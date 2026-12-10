// SPDX-License-Identifier: MPL-2.0
//! Host-only credential storage and one-use fill authorization prototype.
//! NOT reachable from web content or the browser UI until sandbox and
//! trusted committed-origin/document identity integration have passed review.

use std::io;
use std::ptr::{null_mut, write_volatile};
use std::time::{Duration, Instant};
use urn_engine::Url;
use windows_sys::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_PERSIST_SESSION, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW,
    CredFree, CredReadW, CredWriteW,
};

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Exact HTTPS origin, including non-default port. No subdomain, path,
/// registrable-domain, HTTP upgrade or cross-frame matching.
#[derive(Clone, Eq, PartialEq)]
pub struct Origin(String);
impl Origin {
    pub fn from_url(url: &Url) -> io::Result<Self> {
        if url.scheme() != "https"
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(invalid("Credential requires an HTTPS origin"));
        }
        Ok(Self(url.origin().ascii_serialization()))
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct DocumentIdentity {
    // Must originate from the trusted host/engine, never a renderer claim.
    pub view: u64,
    pub generation: u64,
}

/// A trusted host confirms an exact target and explicit user gesture.
/// The consumed grant is not a bearer token and is never serialized.
pub struct FillGrant {
    document: DocumentIdentity,
    origin: Origin,
    deadline: Instant,
}

impl FillGrant {
    pub fn issue(
        document: DocumentIdentity,
        page: &Url,
        form: &Url,
        top_level: bool,
        approved: bool,
        now: Instant,
    ) -> io::Result<Self> {
        if !top_level || !approved || document.view == 0 || document.generation == 0 {
            return Err(invalid("Fill requires a confirmed top-level document"));
        }
        let origin = Origin::from_url(page)?;
        if origin != Origin::from_url(form)? {
            return Err(invalid("Form action has a different origin"));
        }
        let deadline = now
            .checked_add(Duration::from_secs(15))
            .ok_or_else(|| invalid("Invalid grant deadline"))?;
        Ok(Self {
            document,
            origin,
            deadline,
        })
    }

    pub fn consume(
        self,
        document: DocumentIdentity,
        page: &Url,
        form: &Url,
        top_level: bool,
        now: Instant,
    ) -> io::Result<Origin> {
        if !top_level
            || self.document != document
            || now >= self.deadline
            || self.origin != Origin::from_url(page)?
            || self.origin != Origin::from_url(form)?
        {
            return Err(invalid("Fill authorization expired or document changed"));
        }
        Ok(self.origin)
    }
}

/// No Debug, Display or Clone for password bytes. Best-effort clearing of
/// our own allocation, not a guarantee against paging, dumps or OS copies.
pub struct Secret(Vec<u8>);
impl Secret {
    pub fn new(bytes: Vec<u8>) -> io::Result<Self> {
        let secret = Self(bytes);
        if secret.0.is_empty() || secret.0.len() > 2048 || std::str::from_utf8(&secret.0).is_err() {
            return Err(invalid("Invalid credential secret"));
        }
        Ok(secret)
    }

    pub fn expose(&self) -> &[u8] {
        &self.0
    }
}
impl Drop for Secret {
    fn drop(&mut self) {
        for byte in &mut self.0 {
            // SAFETY: The byte is uniquely borrowed and valid for this write.
            unsafe { write_volatile(byte, 0) };
        }
    }
}

pub struct Vault {
    namespace: String,
    session_only: bool,
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

impl Vault {
    /// A namespace is a trusted profile identifier, not a website-supplied
    /// value. The prototype stores one explicitly chosen account per origin.
    pub fn new(namespace: &str, session_only: bool) -> io::Result<Self> {
        if namespace.is_empty()
            || namespace.len() > 80
            || !namespace
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err(invalid("Invalid credential profile namespace"));
        }
        Ok(Self {
            namespace: namespace.to_owned(),
            session_only,
        })
    }

    fn target(&self, origin: &Origin) -> Vec<u16> {
        wide(&format!("URN-Preview-v1/{}/{}", self.namespace, origin.0))
    }

    /// Call only after explicit host-side consent. No automatically captured
    /// page password, no enumeration of other applications' credentials.
    pub fn store(&self, origin: &Origin, username: &str, secret: &mut Secret) -> io::Result<()> {
        if username.is_empty()
            || username.encode_utf16().count() > 256
            || username.chars().any(char::is_control)
        {
            return Err(invalid("Invalid credential username"));
        }
        let mut target = self.target(origin);
        let mut username = wide(username);
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            UserName: username.as_mut_ptr(),
            CredentialBlobSize: secret.0.len() as u32,
            CredentialBlob: secret.0.as_mut_ptr(),
            Persist: if self.session_only {
                CRED_PERSIST_SESSION
            } else {
                CRED_PERSIST_LOCAL_MACHINE
            },
            ..Default::default()
        };
        // SAFETY: All pointed-to buffers are valid for this synchronous call.
        if unsafe { CredWriteW(&credential, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// The host supplies a trusted current document identity and consumes the
    /// grant here, immediately before the OS credential read.
    pub fn read_for_fill(
        &self,
        grant: FillGrant,
        document: DocumentIdentity,
        page: &Url,
        form: &Url,
        top_level: bool,
        now: Instant,
    ) -> io::Result<(String, Secret)> {
        let origin = grant.consume(document, page, form, top_level, now)?;
        self.read(&origin)
    }

    fn read(&self, origin: &Origin) -> io::Result<(String, Secret)> {
        let target = self.target(origin);
        let mut raw: *mut CREDENTIALW = null_mut();
        // SAFETY: target is NUL-terminated; raw receives an OS-owned allocation.
        if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if raw.is_null() {
            return Err(invalid("Credential response missing"));
        }
        struct Allocation(*mut CREDENTIALW);
        impl Drop for Allocation {
            fn drop(&mut self) {
                // SAFETY: This allocation is returned by CredReadW exactly once.
                unsafe { CredFree(self.0.cast()) };
            }
        }
        let allocation = Allocation(raw);
        // SAFETY: CredReadW returned this allocation, held by the guard.
        let credential = unsafe { &*allocation.0 };
        let count = credential.CredentialBlobSize as usize;
        if credential.Type != CRED_TYPE_GENERIC
            || count == 0
            || count > 2048
            || credential.CredentialBlob.is_null()
            || credential.UserName.is_null()
        {
            return Err(invalid("Invalid credential response"));
        }
        // SAFETY: Windows returns a blob of CredentialBlobSize bytes.
        let blob = unsafe { std::slice::from_raw_parts_mut(credential.CredentialBlob, count) };
        let secret = Secret::new(blob.to_vec());
        for byte in blob {
            unsafe { write_volatile(byte, 0) };
        }
        let secret = secret?;
        // SAFETY: Windows promises a NUL-terminated username in this structure.
        // Check the prototype's bound before copying any more than 256 units.
        let mut length = 0;
        while length <= 256 && unsafe { *credential.UserName.add(length) } != 0 {
            length += 1;
        }
        if length == 0 || length > 256 {
            return Err(invalid("Invalid username response"));
        }
        let user =
            String::from_utf16(unsafe { std::slice::from_raw_parts(credential.UserName, length) })
                .map_err(|_| invalid("Invalid username encoding"))?;
        Ok((user, secret))
    }

    pub fn remove(&self, origin: &Origin) -> io::Result<()> {
        let target = self.target(origin);
        // SAFETY: target is a valid NUL-terminated UTF-16 string.
        if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Host/engine-assigned target. Form and field IDs must be minted by a
/// trusted document service, not accepted as selectors supplied by web content.
#[derive(Clone, PartialEq, Eq)]
pub struct FillTarget {
    pub document: DocumentIdentity,
    pub page: Url,
    pub action: Url,
    pub form: u64,
    pub username_field: u64,
    pub password_field: u64,
    pub top_level: bool,
}

impl FillTarget {
    fn validate(&self) -> io::Result<Origin> {
        if !self.top_level
            || self.document.view == 0
            || self.document.generation == 0
            || self.form == 0
            || self.username_field == 0
            || self.password_field == 0
            || self.username_field == self.password_field
        {
            return Err(invalid("Invalid trusted fill target"));
        }
        let origin = Origin::from_url(&self.page)?;
        if origin != Origin::from_url(&self.action)? {
            return Err(invalid("Cross-origin form action"));
        }
        Ok(origin)
    }
}

/// This is a host-internal contract, not a renderer IPC message or web API.
/// A real implementation MUST check the same committed document, form and
/// field identity atomically inside the trusted typed autofill operation.
/// The renderer must not be given a reusable vault access capability.
pub trait TrustedFormPort {
    fn is_confined(&self) -> bool;
    fn current_target(&self) -> io::Result<FillTarget>;
    fn deliver_checked(
        &mut self,
        target: &FillTarget,
        username: &str,
        password: &Secret,
    ) -> io::Result<()>;
}

/// Explicit host gesture and native confirmation, then revalidation before
/// credential retrieval and again immediately before typed delivery.
/// No password travels in a JS source string, URL, console or generic event.
/// Once placed in a normal input element the page may read its own value;
/// this interface does not promise secrecy from the authorized origin.
pub fn fill_confirmed(
    vault: &Vault,
    port: &mut impl TrustedFormPort,
    host_gesture: bool,
    confirm: impl FnOnce(&str) -> bool,
) -> io::Result<()> {
    fill_with_reader(port, host_gesture, confirm, |grant, target, now| {
        vault.read_for_fill(
            grant,
            target.document,
            &target.page,
            &target.action,
            target.top_level,
            now,
        )
    })
}

fn fill_with_reader(
    port: &mut impl TrustedFormPort,
    host_gesture: bool,
    confirm: impl FnOnce(&str) -> bool,
    read: impl FnOnce(FillGrant, &FillTarget, Instant) -> io::Result<(String, Secret)>,
) -> io::Result<()> {
    if !host_gesture || !port.is_confined() {
        return Err(invalid(
            "Credential fill requires trusted confined host gesture",
        ));
    }
    let target = port.current_target()?;
    let origin = target.validate()?;
    if !confirm(&origin.0) {
        return Err(invalid("Credential fill declined"));
    }
    if !port.is_confined() || port.current_target()? != target {
        return Err(invalid("Document or form changed during confirmation"));
    }
    let now = Instant::now();
    let grant = FillGrant::issue(
        target.document,
        &target.page,
        &target.action,
        target.top_level,
        true,
        now,
    )?;
    let (username, password) = read(grant, &target, now)?;
    if !port.is_confined()
        || port.current_target()? != target
        || now.elapsed() >= Duration::from_secs(15)
    {
        return Err(invalid("Document or form changed before delivery"));
    }
    // The final target check inside deliver_checked is indispensable: the
    // renderer may navigate between this check and actual field mutation.
    port.deliver_checked(&target, &username, &password)
}

#[cfg(test)]
mod fill_coordinator_tests {
    use super::*;
    use std::cell::Cell;
    struct FakePort {
        target: FillTarget,
        reads: Cell<u32>,
        change_on: Option<u32>,
        confined: bool,
        deliveries: u32,
    }
    impl TrustedFormPort for FakePort {
        fn is_confined(&self) -> bool {
            self.confined
        }
        fn current_target(&self) -> io::Result<FillTarget> {
            let count = self.reads.get() + 1;
            self.reads.set(count);
            let mut t = self.target.clone();
            if self.change_on.is_some_and(|n| count >= n) {
                t.document.generation += 1;
            }
            Ok(t)
        }
        fn deliver_checked(
            &mut self,
            target: &FillTarget,
            username: &str,
            password: &Secret,
        ) -> io::Result<()> {
            if self.current_target()? != *target {
                return Err(invalid("changed at mutation"));
            }
            assert_eq!(username, "synthetic");
            assert!(password.expose() == b"synthetic-only");
            self.deliveries += 1;
            Ok(())
        }
    }
    fn port() -> FakePort {
        FakePort {
            target: FillTarget {
                document: DocumentIdentity {
                    view: 1,
                    generation: 1,
                },
                page: Url::parse("https://example.org/login").unwrap(),
                action: Url::parse("https://example.org/submit").unwrap(),
                form: 1,
                username_field: 2,
                password_field: 3,
                top_level: true,
            },
            reads: Cell::new(0),
            change_on: None,
            confined: true,
            deliveries: 0,
        }
    }
    fn reader(grant: FillGrant, t: &FillTarget, now: Instant) -> io::Result<(String, Secret)> {
        grant.consume(t.document, &t.page, &t.action, t.top_level, now)?;
        Ok(("synthetic".into(), Secret::new(b"synthetic-only".to_vec())?))
    }
    #[test]
    fn no_read_before_confirmation_or_if_target_changed() {
        let mut p = port();
        assert!(
            fill_with_reader(
                &mut p,
                true,
                |_| false,
                |_, _, _| panic!("read before consent")
            )
            .is_err()
        );
        let mut p = port();
        p.confined = false;
        assert!(
            fill_with_reader(
                &mut p,
                true,
                |_| panic!("prompt in unconfined mode"),
                |_, _, _| panic!("read")
            )
            .is_err()
        );
        let mut p = port();
        p.change_on = Some(2);
        assert!(
            fill_with_reader(
                &mut p,
                true,
                |_| true,
                |_, _, _| panic!("read after navigation")
            )
            .is_err()
        );
    }
    #[test]
    fn recheck_after_read_and_at_delivery() {
        for count in [3, 4] {
            let mut p = port();
            p.change_on = Some(count);
            assert!(fill_with_reader(&mut p, true, |_| true, reader).is_err());
            assert_eq!(p.deliveries, 0);
        }
        let mut p = port();
        fill_with_reader(
            &mut p,
            true,
            |origin| origin == "https://example.org",
            reader,
        )
        .unwrap();
        assert_eq!(p.deliveries, 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grant_is_exact_origin_and_document_bound() {
        let page = Url::parse("https://example.org/login").unwrap();
        let form = Url::parse("https://example.org:443/submit").unwrap();
        let other = Url::parse("https://sub.example.org/submit").unwrap();
        let port = Url::parse("https://example.org:444/submit").unwrap();
        let http = Url::parse("http://example.org/submit").unwrap();
        let doc = DocumentIdentity {
            view: 1,
            generation: 1,
        };
        let now = Instant::now();
        for wrong in [&other, &port, &http] {
            assert!(FillGrant::issue(doc, &page, wrong, true, true, now).is_err());
        }
        assert!(FillGrant::issue(doc, &page, &form, false, true, now).is_err());
        assert!(FillGrant::issue(doc, &page, &form, true, false, now).is_err());
        let issue = || FillGrant::issue(doc, &page, &form, true, true, now).unwrap();
        assert!(issue().consume(doc, &page, &form, true, now).is_ok());
        assert!(
            issue()
                .consume(
                    DocumentIdentity {
                        view: 1,
                        generation: 2
                    },
                    &page,
                    &form,
                    true,
                    now
                )
                .is_err()
        );
        assert!(
            issue()
                .consume(doc, &page, &form, true, now + Duration::from_secs(15))
                .is_err()
        );
    }

    #[test]
    #[ignore = "explicit local Windows Credential Manager synthetic roundtrip"]
    fn synthetic_os_vault_roundtrip() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let vault = Vault::new(&format!("test-{}-{nonce}", std::process::id()), true).unwrap();
        let origin = Origin::from_url(&Url::parse("https://urn.invalid/").unwrap()).unwrap();
        let mut secret = Secret::new(b"synthetic-only".to_vec()).unwrap();
        vault.store(&origin, "test", &mut secret).unwrap();
        struct Cleanup<'a>(&'a Vault, &'a Origin);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = self.0.remove(self.1);
            }
        }
        let cleanup = Cleanup(&vault, &origin);
        let page = Url::parse("https://urn.invalid/").unwrap();
        let doc = DocumentIdentity {
            view: 1,
            generation: 1,
        };
        let now = Instant::now();
        let grant = FillGrant::issue(doc, &page, &page, true, true, now).unwrap();
        let (user, recovered) = vault
            .read_for_fill(grant, doc, &page, &page, true, now)
            .unwrap();
        assert_eq!(user, "test");
        assert!(recovered.expose() == b"synthetic-only");
        drop(cleanup);
        assert!(vault.read(&origin).is_err());
    }
}
