//! A throw-away PKI for development and tests. NOT for production: keys are written in the clear.
use rcgen::{BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use std::path::Path;

pub struct Pem {
    pub cert: String,
    pub key: String,
}

pub struct Pki {
    pub ca: Pem,
    pub server: Pem,
    /// Client certificates by common name.
    pub clients: Vec<(String, Pem)>,
}

/// Host names and addresses the server certificate is valid for: loopback and the compose service names.
pub const SERVER_NAMES: [&str; 7] = ["localhost", "127.0.0.1", "sdv-lab.local", "gateway", "kuksa", "mosquitto", "sdv-gateway"];

pub fn generate(client_names: &[&str]) -> Result<Pki, rcgen::Error> {
    let ca_key = KeyPair::generate()?;
    let mut ca_params = CertificateParams::new(Vec::<String>::new())?;
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.distinguished_name.push(DnType::CommonName, "SDV Lab test CA");
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign, KeyUsagePurpose::DigitalSignature];
    let ca_cert = ca_params.self_signed(&ca_key)?;
    let issuer = Issuer::new(ca_params, ca_key);

    let leaf = |names: Vec<String>, cn: &str, usage: ExtendedKeyUsagePurpose| -> Result<Pem, rcgen::Error> {
        let key = KeyPair::generate()?;
        let mut p = CertificateParams::new(names)?;
        p.distinguished_name.push(DnType::CommonName, cn);
        p.extended_key_usages = vec![usage];
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature, KeyUsagePurpose::KeyEncipherment];
        let c = p.signed_by(&key, &issuer)?;
        Ok(Pem { cert: c.pem(), key: key.serialize_pem() })
    };
    let server = leaf(SERVER_NAMES.iter().map(|s| s.to_string()).collect(), "sdv-lab server", ExtendedKeyUsagePurpose::ServerAuth)?;
    let mut clients = Vec::new();
    for n in client_names {
        clients.push((n.to_string(), leaf(vec![n.to_string()], n, ExtendedKeyUsagePurpose::ClientAuth)?));
    }
    Ok(Pki { ca: Pem { cert: ca_cert.pem(), key: String::new() }, server, clients })
}

impl Pki {
    /// Write ca.pem, server.pem/.key and <client>.pem/.key into `dir`.
    pub fn write(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join("ca.pem"), &self.ca.cert)?;
        std::fs::write(dir.join("server.pem"), &self.server.cert)?;
        std::fs::write(dir.join("server.key"), &self.server.key)?;
        for (n, p) in &self.clients {
            std::fs::write(dir.join(format!("{n}.pem")), &p.cert)?;
            std::fs::write(dir.join(format!("{n}.key")), &p.key)?;
        }
        Ok(())
    }
    pub fn client(&self, name: &str) -> &Pem {
        &self.clients.iter().find(|(n, _)| n == name).expect("client generated").1
    }
}
