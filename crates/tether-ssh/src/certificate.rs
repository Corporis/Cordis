//! OpenSSH certificates (PROTOCOL.certkeys): a user's, offered with the
//! key it certifies, and a host's, checked against the authorities a
//! verifier trusts for that host. Which authorities those are is policy,
//! and belongs above.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use russh::keys::ssh_key::{Certificate, HashAlg, PublicKey, certificate::CertType};

use crate::key::KeyError;

/// What a certificate says about itself, for showing and for checking
/// before a login is tried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertificateInfo {
    /// The issuer's name for it (`-I`).
    pub key_id: String,
    /// Who it is valid for; empty is anyone.
    pub principals: Vec<String>,
    pub valid_after: SystemTime,
    /// `None` is forever.
    pub valid_before: Option<SystemTime>,
}

impl CertificateInfo {
    /// Whether it has run out at `now`.
    pub fn expired_at(&self, now: SystemTime) -> bool {
        self.valid_before.is_some_and(|before| now >= before)
    }
}

/// Reads a `*-cert.pub` line.
pub fn read_certificate(text: &str) -> Result<CertificateInfo, KeyError> {
    Ok(info(&parse(text)?))
}

pub(crate) fn parse(text: &str) -> Result<Certificate, KeyError> {
    Certificate::from_openssh(text.trim())
        .map_err(|error| KeyError::Unreadable { cause: error.to_string() })
}

pub(crate) fn info(certificate: &Certificate) -> CertificateInfo {
    let at = |seconds: u64| UNIX_EPOCH + Duration::from_secs(seconds);
    CertificateInfo {
        key_id: certificate.key_id().to_owned(),
        principals: certificate.valid_principals().to_vec(),
        valid_after: at(certificate.valid_after()),
        valid_before: (certificate.valid_before() != u64::MAX)
            .then(|| at(certificate.valid_before())),
    }
}

/// A host's certificate, checked as OpenSSH checks one against
/// `@cert-authority`: a host certificate, signed by one of `authorities`
/// (OpenSSH public key lines), valid now, naming `host` among its
/// principals, and with no critical option, since none is defined for
/// hosts. The authority's `SHA256:` fingerprint, or why it does not hold.
pub(crate) fn check_host(
    certificate: &Certificate,
    host: &str,
    authorities: &[String],
) -> Result<String, String> {
    if certificate.cert_type() != CertType::Host {
        return Err("Its certificate is not a host certificate.".into());
    }
    let trusted: Vec<_> = authorities
        .iter()
        .filter_map(|line| PublicKey::from_openssh(line.trim()).ok())
        .map(|key| key.fingerprint(HashAlg::Sha256))
        .collect();
    let signer = certificate.signature_key().fingerprint(HashAlg::Sha256);
    if !trusted.contains(&signer) {
        return Err("Its certificate is signed by an authority not trusted for it.".into());
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
    if certificate.validate_at(now, &trusted).is_err() {
        let expired = info(certificate).expired_at(SystemTime::now());
        return Err(if expired {
            "Its certificate has expired.".into()
        } else {
            "Its certificate is not valid.".into()
        });
    }
    let principals = certificate.valid_principals();
    if !principals.is_empty() && !principals.iter().any(|name| name.eq_ignore_ascii_case(host)) {
        return Err(format!("Its certificate is not for {host}."));
    }
    if !certificate.critical_options().is_empty() {
        return Err("Its certificate carries options this client does not know.".into());
    }
    Ok(signer.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::ssh_key::{Algorithm, PrivateKey, certificate::Builder};

    fn signed(kind: CertType, principals: &[&str], until: u64) -> (Certificate, String) {
        let authority = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("a CA");
        let host = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("a host key");
        let mut builder =
            Builder::new_with_random_nonce(&mut rand::rng(), host.public_key(), 0, until)
                .expect("dates");
        builder.cert_type(kind).expect("type").key_id("lab").expect("id");
        for principal in principals {
            builder.valid_principal(*principal).expect("principal");
        }
        let certificate = builder.sign(&authority).expect("signed");
        (certificate, authority.public_key().to_openssh().expect("a line"))
    }

    #[test]
    fn a_host_certificate_from_a_trusted_authority_for_this_host_holds() {
        let (certificate, authority) = signed(CertType::Host, &["lab.example"], u64::MAX);
        let held = check_host(&certificate, "LAB.example", std::slice::from_ref(&authority));
        assert!(held.is_ok_and(|fingerprint| fingerprint.starts_with("SHA256:")));
        assert!(
            check_host(&certificate, "other.example", std::slice::from_ref(&authority)).is_err()
        );
        assert!(check_host(&certificate, "lab.example", &[]).is_err(), "no authority");
        let line = certificate.to_openssh().expect("a line");
        let read = read_certificate(&line).expect("read back");
        assert_eq!((read.key_id.as_str(), read.valid_before), ("lab", None));
    }

    #[test]
    fn an_expired_or_user_certificate_does_not_hold_for_a_host() {
        let (expired, authority) = signed(CertType::Host, &["lab.example"], 1);
        assert_eq!(
            check_host(&expired, "lab.example", &[authority]),
            Err("Its certificate has expired.".into())
        );
        let (user, authority) = signed(CertType::User, &["lab.example"], u64::MAX);
        assert!(check_host(&user, "lab.example", &[authority]).is_err());
        let info = read_certificate(&expired.to_openssh().unwrap()).unwrap();
        assert!(info.expired_at(SystemTime::now()));
    }
}
