//! Encrypted positions: this computer's own certificate, and the port that
//! takes both TLS and plain HTTP.
//!
//! No certificate authority is involved: the QR code scanned by the phone
//! holds the certificate's fingerprint, next to the token. The phone then
//! accepts this one certificate only. Nothing about it is exchanged over the
//! network, so nobody can step in at the first connection.

use std::io::Write;
use std::net::SocketAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use ring::digest;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::net::{TcpListener, TcpStream};

/// First byte of a TLS connection (a handshake record); no HTTP method starts with it.
const TLS_HANDSHAKE: u8 = 0x16;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Phones send a batch and come back later: nothing legitimate stays longer.
const CONNECTION_LIFETIME: Duration = Duration::from_secs(300);
const MAX_CONNECTIONS: usize = 64;

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// This computer's certificate, created once and kept in a private file next to the database.
pub struct Identity {
    certificate: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
}

impl Identity {
    pub fn load_or_create(path: &Path) -> Result<Identity> {
        if !path.exists() {
            Self::create(path).with_context(|| format!("creating {}", path.display()))?;
        }
        let pem = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let bad = |e| anyhow::anyhow!("{} is damaged ({e}): delete it, then scan the QR code again on the phone", path.display());
        Ok(Identity {
            certificate: CertificateDer::from_pem_slice(&pem).map_err(bad)?,
            key: PrivateKeyDer::from_pem_slice(&pem).map_err(bad)?,
        })
    }

    fn create(path: &Path) -> Result<()> {
        let made = rcgen::generate_simple_self_signed(vec!["pingtray".to_string()])?;
        // complete or absent, never half written
        let partial = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&partial)?;
        file.write_all(made.signing_key.serialize_pem().as_bytes())?;
        file.write_all(made.cert.pem().as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&partial, path)?;
        Ok(())
    }

    /// SHA-256 of the certificate, as hex.
    pub fn fingerprint(&self) -> String {
        hex(digest::digest(&digest::SHA256, &self.certificate).as_ref())
    }

    fn acceptor(&self) -> Result<tokio_rustls::TlsAcceptor> {
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(vec![self.certificate.clone()], self.key.clone_key())?;
        Ok(Arc::new(config).into())
    }
}

/// Takes connections on `listen` and passes them on: decrypted to `encrypted`
/// when they are TLS, as they are to `plain` otherwise.
pub fn spawn_front(listen: SocketAddr, identity: Option<&Identity>, encrypted: SocketAddr, plain: SocketAddr) -> Result<()> {
    let acceptor = identity.map(Identity::acceptor).transpose()?;
    let listener = std::net::TcpListener::bind(listen).with_context(|| format!("listening on {listen}"))?;
    listener.set_nonblocking(true)?;
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    std::thread::spawn(move || {
        runtime.block_on(async move {
            let listener = match TcpListener::from_std(listener) {
                Ok(l) => l,
                Err(e) => return tracing::error!("location endpoint: {e}"),
            };
            let slots = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
            loop {
                let Ok(slot) = slots.clone().acquire_owned().await else { return };
                let stream = match listener.accept().await {
                    Ok((stream, _)) => stream,
                    Err(e) => {
                        tracing::warn!("location endpoint: {e}");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                };
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let _slot = slot;
                    if let Ok(Err(e)) = tokio::time::timeout(CONNECTION_LIFETIME, relay(stream, acceptor, encrypted, plain)).await {
                        tracing::debug!("location endpoint: {e:#}");
                    }
                });
            }
        })
    });
    Ok(())
}

async fn relay(mut stream: TcpStream, acceptor: Option<tokio_rustls::TlsAcceptor>, encrypted: SocketAddr, plain: SocketAddr) -> Result<()> {
    let mut first = [0u8; 1];
    let n = tokio::time::timeout(HANDSHAKE_TIMEOUT, stream.peek(&mut first)).await??;
    if n == 1 && first[0] == TLS_HANDSHAKE {
        let acceptor = acceptor.context("no certificate")?;
        let mut tls = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await??;
        let mut inner = TcpStream::connect(encrypted).await?;
        tokio::io::copy_bidirectional(&mut tls, &mut inner).await?;
    } else if n == 1 {
        let mut inner = TcpStream::connect(plain).await?;
        tokio::io::copy_bidirectional(&mut stream, &mut inner).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_kept_and_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pingtray-id-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("identity.pem");
        let _ = std::fs::remove_file(&path);
        let made = Identity::load_or_create(&path).unwrap().fingerprint();
        assert_eq!(Identity::load_or_create(&path).unwrap().fingerprint(), made);
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::write(&path, "x").unwrap();
        assert!(Identity::load_or_create(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
