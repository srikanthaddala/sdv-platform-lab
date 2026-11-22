//! TLS for the gateway's TCP protocols: DoIP over TLS (ISO 13400-2, port 3496), MQTT with client certificates, and the
//! KUKSA gRPC link. Certificates are PEM; `cargo run -p xtask -- certs` makes a test PKI.
use std::sync::Arc;
use tokio_rustls::rustls::{
    self,
    pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer},
    server::WebPkiClientVerifier,
    ClientConfig, RootCertStore, ServerConfig,
};

/// Pick one crypto provider for the process (several crates enable different ones).
pub fn install_crypto() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

fn certs(pem: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    let v: Result<Vec<_>, _> = CertificateDer::pem_slice_iter(pem.as_bytes()).collect();
    let v = v.map_err(|e| format!("certificate PEM: {e}"))?;
    if v.is_empty() {
        return Err("no certificate in PEM".into());
    }
    Ok(v)
}

fn key(pem: &str) -> Result<PrivateKeyDer<'static>, String> {
    PrivateKeyDer::from_pem_slice(pem.as_bytes()).map_err(|e| format!("private key PEM: {e}"))
}

fn roots(ca_pem: &str) -> Result<RootCertStore, String> {
    let mut r = RootCertStore::empty();
    for c in certs(ca_pem)? {
        r.add(c).map_err(|e| format!("CA certificate: {e}"))?;
    }
    Ok(r)
}

/// Server side. With `client_ca`, clients must present a certificate signed by it (mutual TLS).
pub fn server_config(cert_pem: &str, key_pem: &str, client_ca: Option<&str>) -> Result<Arc<ServerConfig>, String> {
    install_crypto();
    let b = ServerConfig::builder();
    let b = match client_ca {
        Some(ca) => {
            let v = WebPkiClientVerifier::builder(Arc::new(roots(ca)?)).build().map_err(|e| e.to_string())?;
            b.with_client_cert_verifier(v)
        }
        None => b.with_no_client_auth(),
    };
    b.with_single_cert(certs(cert_pem)?, key(key_pem)?).map(Arc::new).map_err(|e| e.to_string())
}

/// Client side, trusting `ca_pem`, optionally presenting a client certificate.
pub fn client_config(ca_pem: &str, client: Option<(&str, &str)>) -> Result<Arc<ClientConfig>, String> {
    install_crypto();
    let b = ClientConfig::builder().with_root_certificates(roots(ca_pem)?);
    match client {
        Some((c, k)) => b.with_client_auth_cert(certs(c)?, key(k)?).map(Arc::new).map_err(|e| e.to_string()),
        None => Ok(Arc::new(b.with_no_client_auth())),
    }
}

/// Read a PEM file, with the path in the error.
pub fn read(path: &str) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
}
