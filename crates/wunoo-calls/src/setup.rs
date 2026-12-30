//! Gives this program the name without which Windows does not let it take calls.
//!
//! The package with that name has to be signed by somebody whom the computer trusts. So an
//! administrator is asked once, and a certificate is made here, for this computer alone: its key
//! signs this one package and is deleted then, so that nothing else can ever be signed with it.
//! Windows trusts such a certificate for packages only, and not for programs or web sites.

use std::{ffi::c_void, fs, mem::size_of, path::PathBuf, ptr};

use anyhow::{Context, Result, bail};
use windows::{
    Foundation::Uri,
    Management::Deployment::{AddPackageOptions, PackageManager},
    Win32::{
        Foundation::{APPMODEL_ERROR_NO_PACKAGE, HWND, SYSTEMTIME},
        Security::Cryptography::*,
        Storage::Packaging::Appx::GetCurrentPackageFullName,
        System::SystemInformation::GetSystemTime,
    },
    core::{HSTRING, IUnknown, Interface, PCSTR, PCWSTR, PSTR, h, s, w},
};

use crate::wait::long;

/// Both as in the package.
const NAME: &str = "Wunoo.Calls";
const WHO: &str = "Wunoo on this computer";
/// As it comes with Wunoo, and once it is signed.
const PLAIN: &str = "wunoo-calls.msix";
const SIGNED: &str = "wunoo-calls-signed.msix";

/// Whether Windows knows who this program is.
pub fn has_name() -> bool {
    let mut n = 0;
    // SAFETY: with no room for the name, it says only how long it is.
    let r = unsafe { GetCurrentPackageFullName(&mut n, None) };
    r != APPMODEL_ERROR_NO_PACKAGE
}

fn dir() -> Result<PathBuf> {
    Ok(std::env::current_exe()?.parent().context("no folder")?.to_path_buf())
}

/// Needs an administrator, but nothing of the user, who may be somebody else.
pub fn trust() -> Result<()> {
    let to = dir()?.join(SIGNED);
    fs::copy(dir()?.join(PLAIN), &to).context("the package is not there")?;
    let key = Key::new()?;
    let cert = certificate(&key)?;
    sign(&to, &cert)?;
    // SAFETY: what is given lives until the end of each call.
    unsafe {
        let store = CertOpenStore(CERT_STORE_PROV_SYSTEM_W, CERT_QUERY_ENCODING_TYPE(0), None, CERT_OPEN_STORE_FLAGS(CERT_SYSTEM_STORE_LOCAL_MACHINE), Some(w!("TrustedPeople").as_ptr().cast()))
            .context("Windows does not let this program say whom to trust")?;
        // Those of earlier times are of no use any more, as nobody has their keys.
        loop {
            let old = CertFindCertificateInStore(store, X509_ASN_ENCODING, 0, CERT_FIND_SUBJECT_STR_W, Some(HSTRING::from(WHO).as_ptr().cast()), None);
            if old.is_null() || CertDeleteCertificateFromStore(old).is_err() {
                break;
            }
        }
        // Only the certificate itself, without a word about where its key was.
        let der = std::slice::from_raw_parts((*cert.0).pbCertEncoded, (*cert.0).cbCertEncoded as usize);
        let r = CertAddEncodedCertificateToStore(Some(store), X509_ASN_ENCODING, der, CERT_STORE_ADD_ALWAYS, None);
        let _ = CertCloseStore(Some(store), 0);
        r.context("Windows does not take the certificate")?;
    }
    Ok(())
}

/// For the user who runs this, once [`trust`] is done.
pub fn register() -> Result<()> {
    forget()?;
    let at = |p: PathBuf| Uri::CreateUri(&HSTRING::from(p.as_path())).context("no address");
    let how = AddPackageOptions::new()?;
    how.SetExternalLocationUri(&at(dir()?)?)?;
    let r = long("the package", PackageManager::new()?.AddPackageByUriAsync(&at(dir()?.join(SIGNED))?, &how), 60);
    let why = |r: &windows::Management::Deployment::DeploymentResult| r.ErrorText().map(|t| t.to_string()).unwrap_or_default();
    match r {
        Ok(r) if r.ExtendedErrorCode().is_ok_and(|e| e.is_err()) => bail!("Windows does not take the package: {}", why(&r)),
        r => r.map(|_| ()),
    }
}

/// Windows ends every program of a package that it takes away, and this is one of them once it has
/// its name. The rest happens without it.
pub fn forget() -> Result<()> {
    let m = PackageManager::new()?;
    let all = m.FindPackagesByUserSecurityIdNamePublisher(h!(""), &HSTRING::from(NAME), &HSTRING::from(format!("CN={WHO}")))?;
    for p in all {
        long("the old package", m.RemovePackageAsync(&p.Id()?.FullName()?), 60)?;
    }
    Ok(())
}

/// Is deleted at the end.
struct Key(NCRYPT_KEY_HANDLE);

impl Key {
    fn new() -> Result<Self> {
        let (mut all, mut key) = (NCRYPT_PROV_HANDLE::default(), NCRYPT_KEY_HANDLE::default());
        let name = HSTRING::from(format!("wunoo-calls-{}", std::process::id()));
        // SAFETY: both are written before they are used.
        unsafe {
            NCryptOpenStorageProvider(&mut all, MS_KEY_STORAGE_PROVIDER, 0)?;
            NCryptCreatePersistedKey(all, &mut key, BCRYPT_RSA_ALGORITHM, &name, CERT_KEY_SPEC(0), NCRYPT_OVERWRITE_KEY_FLAG).context("no key")?;
            let key = Self(key);
            NCryptSetProperty(key.0.into(), NCRYPT_LENGTH_PROPERTY, &3072u32.to_le_bytes(), NCRYPT_FLAGS(0))?;
            NCryptFinalizeKey(key.0, NCRYPT_FLAGS(0)).context("no key")?;
            Ok(key)
        }
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: nobody uses it any more.
        if let Err(e) = unsafe { NCryptDeleteKey(self.0, 0) } {
            eprintln!("the key is still there: {e}");
        }
    }
}

struct Cert(*mut CERT_CONTEXT);

impl Drop for Cert {
    fn drop(&mut self) {
        // SAFETY: it is this one's own.
        let _ = unsafe { CertFreeCertificateContext(Some(self.0)) };
    }
}

fn certificate(key: &Key) -> Result<Cert> {
    let mut name = [0u8; 128];
    let mut long = name.len() as u32;
    // Not an authority, may only sign, and only programs.
    let (mut leaf, mut usage, mut code) = ([0x30, 0], [3, 2, 7, 0x80], [0x30, 10, 6, 8, 0x2b, 6, 1, 5, 5, 7, 3, 3]);
    let ext = |oid: PCSTR, critical: bool, v: &mut [u8]| CERT_EXTENSION {
        pszObjId: PSTR(oid.0.cast_mut()),
        fCritical: critical.into(),
        Value: CRYPT_INTEGER_BLOB { cbData: v.len() as u32, pbData: v.as_mut_ptr() },
    };
    let mut all = [ext(s!("2.5.29.19"), true, &mut leaf), ext(s!("2.5.29.15"), true, &mut usage), ext(s!("2.5.29.37"), false, &mut code)];
    // SAFETY: everything that is pointed to lives until the end of this.
    unsafe {
        CertStrToNameW(X509_ASN_ENCODING, &HSTRING::from(format!("CN={WHO}")), CERT_X500_NAME_STR, None, Some(name.as_mut_ptr()), &mut long, None)?;
        let begin = GetSystemTime();
        let end = SYSTEMTIME { wYear: begin.wYear + 30, wDay: begin.wDay.min(28), ..begin };
        let sha = CRYPT_ALGORITHM_IDENTIFIER { pszObjId: PSTR(s!("1.2.840.113549.1.1.11").0.cast_mut()), ..Default::default() };
        let c = CertCreateSelfSignCertificate(
            Some(HCRYPTPROV_OR_NCRYPT_KEY_HANDLE(key.0.0)),
            &CRYPT_INTEGER_BLOB { cbData: long, pbData: name.as_mut_ptr() },
            CERT_CREATE_SELFSIGN_FLAGS(0),
            None,
            Some(&sha),
            Some(&begin),
            Some(&end),
            Some(&CERT_EXTENSIONS { cExtension: all.len() as u32, rgExtension: all.as_mut_ptr() }),
        );
        if c.is_null() {
            return Err(windows::core::Error::from_thread()).context("no certificate");
        }
        Ok(Cert(c))
    }
}

/// What the part of Windows that signs packages wants besides, as its documentation has it.
#[repr(C)]
struct How {
    flags: u32,
    subject: *const SIGNER_SUBJECT_INFO,
    cert: *const SIGNER_CERT,
    signature: *const SIGNER_SIGNATURE_INFO,
    provider: *const c_void,
    stamp: u32,
    stamp_kind: PCSTR,
    stamp_from: PCWSTR,
    attributes: *const c_void,
    sip: *mut Sip,
    context: *mut *mut SIGNER_CONTEXT,
    policy: *const c_void,
    reserved: *const c_void,
}

#[repr(C)]
struct Sip {
    how: *mut How,
    state: *mut c_void,
}

fn sign(file: &std::path::Path, cert: &Cert) -> Result<()> {
    let name = HSTRING::from(file);
    let mut index = 0u32;
    let mut f = SIGNER_FILE_INFO { cbSize: size_of::<SIGNER_FILE_INFO>() as u32, pwszFileName: PCWSTR(name.as_ptr()), ..Default::default() };
    let subject = SIGNER_SUBJECT_INFO {
        cbSize: size_of::<SIGNER_SUBJECT_INFO>() as u32,
        pdwIndex: &mut index,
        dwSubjectChoice: SIGNER_SUBJECT_FILE,
        Anonymous: SIGNER_SUBJECT_INFO_0 { pSignerFileInfo: &mut f },
    };
    let mut store = SIGNER_CERT_STORE_INFO { cbSize: size_of::<SIGNER_CERT_STORE_INFO>() as u32, pSigningCert: cert.0, dwCertPolicy: SIGNER_CERT_POLICY_CHAIN_NO_ROOT, ..Default::default() };
    let by = SIGNER_CERT {
        cbSize: size_of::<SIGNER_CERT>() as u32,
        dwCertChoice: SIGNER_CERT_STORE,
        Anonymous: SIGNER_CERT_0 { pCertStoreInfo: &mut store },
        hwnd: HWND::default(),
    };
    let signature = SIGNER_SIGNATURE_INFO { cbSize: size_of::<SIGNER_SIGNATURE_INFO>() as u32, algidHash: CALG_SHA_256, dwAttrChoice: SIGNER_NO_ATTR, ..Default::default() };
    let mut done: *mut SIGNER_CONTEXT = ptr::null_mut();
    let mut sip = Sip { how: ptr::null_mut(), state: ptr::null_mut() };
    let mut how = How {
        flags: 0,
        subject: &subject,
        cert: &by,
        signature: &signature,
        provider: ptr::null(),
        stamp: 0,
        stamp_kind: PCSTR::null(),
        stamp_from: PCWSTR::null(),
        attributes: ptr::null(),
        sip: &mut sip,
        context: &mut done,
        policy: ptr::null(),
        reserved: ptr::null(),
    };
    sip.how = &mut how;
    // SAFETY: all of it lives until the end of this, and what comes back is let go of.
    unsafe {
        let r = SignerSignEx2(
            SIGNER_SIGN_FLAGS(0), &subject, &by, &signature, None, None, PCSTR::null(), PCWSTR::null(), None,
            Some((&raw const sip).cast()), &mut done, None, None,
        );
        if !done.is_null() {
            let _ = SignerFreeSignerContext(done);
        }
        if !sip.state.is_null() {
            drop(IUnknown::from_raw(sip.state));
        }
        r.context("Windows cannot sign the package")
    }
}
