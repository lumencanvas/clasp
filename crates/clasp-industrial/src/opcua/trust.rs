//! Which server certificates the gateway trusts, when a security policy
//! is on (or a password is sent over an unsecured channel).
//!
//! - `first` (the default): the certificate a server shows the first time
//!   is kept under `<pki_dir>/pinned/`, and only that one is trusted after,
//!   as SSH does with host keys. A changed certificate is refused until
//!   its pinned file is deleted.
//! - `listed`: only certificates in `<pki_dir>/trusted/certs/`. One not
//!   there is saved to `<pki_dir>/rejected/certs/` and refused, to be
//!   moved across once checked, as most OPC UA clients do.
//! - `any`: every certificate. For a test bench, never a plant.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing::info;
use ua::crypto::{CertificateValidationContext, X509};
use ua::types::{DateTime, Error, StatusCode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    First,
    Listed,
    Any,
}

impl Trust {
    pub fn parse(text: &str) -> Result<Trust, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "first" | "pin" => Ok(Trust::First),
            "listed" | "list" | "trusted" => Ok(Trust::Listed),
            "any" | "all" => Ok(Trust::Any),
            other => Err(format!("trust {other:?} is first, listed or any")),
        }
    }
}

/// Why the last certificate was refused, in words for the bridge status.
pub(super) type Complaint = Arc<Mutex<Option<String>>>;

/// The file a server's pinned certificate is kept in.
pub(super) fn pinned_file(pki_dir: &Path, url: &str) -> PathBuf {
    let name: String = url
        .trim_start_matches("opc.tcp://")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    pki_dir.join("pinned").join(format!("{name}.der"))
}

/// A validator that trusts the first certificate seen in `file` and only
/// that one after.
pub(super) fn pinning(
    file: PathBuf,
    complaint: Complaint,
) -> impl Fn(&X509, &CertificateValidationContext<'_>) -> Result<(), Error> + Send + Sync {
    move |certificate, _context| {
        let refuse = |why: String| {
            *complaint.lock().unwrap_or_else(|e| e.into_inner()) = Some(why.clone());
            Err(Error::new(StatusCode::BadCertificateUntrusted, why))
        };
        let der = match certificate.to_der() {
            Ok(der) => der,
            Err(e) => return refuse(format!("the server's certificate does not read: {e}")),
        };
        if let Err(e) = certificate.is_time_valid(&DateTime::now().as_chrono()) {
            return refuse(format!("the server's certificate is out of date: {e}"));
        }
        match std::fs::read(&file) {
            Ok(pinned) if pinned == der => Ok(()),
            Ok(_) => refuse(format!(
                "the server's certificate changed since it was first trusted; \
                 if that is expected, delete {}",
                file.display()
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let saved = file
                    .parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| std::fs::write(&file, &der));
                match saved {
                    Ok(()) => {
                        info!(
                            "opcua: trusting the server's certificate {} from now on, kept in {}",
                            certificate.thumbprint().as_hex_string(),
                            file.display()
                        );
                        Ok(())
                    }
                    Err(e) => refuse(format!("cannot keep the server's certificate: {e}")),
                }
            }
            Err(e) => refuse(format!("cannot read {}: {e}", file.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_reads_its_three_words() {
        assert_eq!(Trust::parse("First"), Ok(Trust::First));
        assert_eq!(Trust::parse("listed"), Ok(Trust::Listed));
        assert_eq!(Trust::parse("any"), Ok(Trust::Any));
        assert!(Trust::parse("yes").is_err());
    }

    #[test]
    fn a_pinned_file_is_named_for_its_endpoint() {
        assert_eq!(
            pinned_file(Path::new("pki"), "opc.tcp://10.0.0.5:4840/plc/ua"),
            Path::new("pki/pinned/10.0.0.5_4840_plc_ua.der")
        );
    }
}
