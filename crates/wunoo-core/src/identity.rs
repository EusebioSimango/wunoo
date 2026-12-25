//! A device *is* its Ed25519 key. Its id is the hash of the public key, so an id
//! learned from a QR code is enough to recognise the device on any network.

use std::{fs, io::Write, path::Path};

use anyhow::{Context, Result, bail};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};

/// Lower-case base32 of SHA-256(SubjectPublicKeyInfo): 52 characters.
pub type DeviceId = String;

pub struct Identity {
    pub id: DeviceId,
    pub cert: CertificateDer<'static>,
    key: Vec<u8>,
}

impl Identity {
    /// Loads the identity in `dir`, creating it on first run.
    pub fn load_or_create(dir: &Path) -> Result<Self> {
        let key_path = dir.join("identity.key");
        let cert_path = dir.join("identity.crt");
        if key_path.exists() && cert_path.exists() {
            let key = fs::read(&key_path).context("reading identity key")?;
            let cert = CertificateDer::from(fs::read(&cert_path)?);
            return Ok(Self { id: id_of_cert(&cert)?, cert, key });
        }
        fs::create_dir_all(dir)?;
        let pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)?;
        // The name carries no meaning; the key is what peers check.
        let mut params = rcgen::CertificateParams::new(vec!["wunoo".to_string()])?;
        params.not_after = rcgen::date_time_ymd(4096, 1, 1);
        let cert = params.self_signed(&pair)?.der().clone();
        let key = pair.serialize_der();
        write_private(&cert_path, &cert)?;
        write_private(&key_path, &key)?;
        Ok(Self { id: id_of_cert(&cert)?, cert, key })
    }

    pub fn private_key(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key.clone()))
    }
}

pub fn id_of_cert(cert: &CertificateDer<'_>) -> Result<DeviceId> {
    let parsed = webpki::EndEntityCert::try_from(cert).context("parsing peer certificate")?;
    let spki = parsed.subject_public_key_info();
    Ok(data_encoding::BASE32_NOPAD.encode(&Sha256::digest(&spki)).to_lowercase())
}

pub fn validate_id(id: &str) -> Result<()> {
    if id.len() != 52 || !id.bytes().all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b)) {
        bail!("not a device id");
    }
    Ok(())
}

/// Atomic, and readable by the owner only.
pub fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    write(path, data, true)
}

/// For what may be lost in a power cut. A busy disk makes nobody wait.
pub fn write_private_soon(path: &Path, data: &[u8]) -> Result<()> {
    write(path, data, false)
}

fn write(path: &Path, data: &[u8], now: bool) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp).with_context(|| format!("writing {}", tmp.display()))?;
    f.write_all(data)?;
    if now {
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_survives_restart() {
        let d = tempfile::tempdir().unwrap();
        let a = Identity::load_or_create(d.path()).unwrap();
        let b = Identity::load_or_create(d.path()).unwrap();
        assert_eq!(a.id, b.id);
        validate_id(&a.id).unwrap();
        let other = tempfile::tempdir().unwrap();
        assert_ne!(a.id, Identity::load_or_create(other.path()).unwrap().id);
    }
}
