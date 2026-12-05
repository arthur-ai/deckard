//! An HTTPS proxy that answers for Google itself, so the engine image (Python's httpx and
//! requests, which honour `HTTPS_PROXY`) reaches the fake Google at the real host names,
//! unchanged.
//!
//! A `CONNECT host:443` is accepted and the tunnel is terminated here with a certificate
//! for `*.googleapis.com`, signed by a CA made for this run; the engine trusts it through
//! `SSL_CERT_FILE` and `REQUESTS_CA_BUNDLE`. What arrives inside is served by the same
//! router as everything else, which reads the `Host` header.
//!
//! The CA and certificate are made with the `openssl` command when the harness starts,
//! into `out/tls/`, and are never reused.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
};

use anyhow::{Context, Result, bail};
use axum::Router;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

/// The CA certificate the engine must trust, and the leaf's key and chain.
pub struct Tls {
    pub ca: PathBuf,
    config: Arc<rustls::ServerConfig>,
}

fn openssl(args: &[&str], dir: &Path) -> Result<()> {
    let status = Command::new("openssl")
        .args(args)
        .current_dir(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("running openssl (needed to make the fake Google's certificate)")?;
    if !status.success() {
        bail!("openssl {} failed", args.join(" "));
    }
    Ok(())
}

pub fn make_tls(dir: &Path) -> Result<Tls> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir)?;
    openssl(&["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", "ca.key"], dir)?;
    openssl(
        &[
            "req", "-x509", "-new", "-key", "ca.key", "-days", "2", "-subj", "/CN=deckard-harness CA", "-addext",
            "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign", "-addext",
            "subjectKeyIdentifier=hash", "-out", "ca.pem",
        ],
        dir,
    )?;
    openssl(&["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", "leaf.key"], dir)?;
    openssl(&["req", "-new", "-key", "leaf.key", "-subj", "/CN=googleapis.com", "-out", "leaf.csr"], dir)?;
    std::fs::write(
        dir.join("leaf.ext"),
        "subjectAltName=DNS:googleapis.com,DNS:*.googleapis.com,DNS:*.jamfcloud.com,DNS:vercel.com,DNS:*.vercel.com\nbasicConstraints=CA:FALSE\n\
         keyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n\
         subjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n",
    )?;
    openssl(
        &[
            "x509", "-req", "-in", "leaf.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-days", "2",
            "-extfile", "leaf.ext", "-out", "leaf.pem",
        ],
        dir,
    )?;
    // The engine runs as another user, and reads the CA.
    {
        let file = "ca.pem";
        let mut perms = std::fs::metadata(dir.join(file))?.permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o644);
        std::fs::set_permissions(dir.join(file), perms)?;
    }
    let chain: Vec<CertificateDer<'static>> =
        CertificateDer::pem_file_iter(dir.join("leaf.pem"))?.collect::<Result<_, _>>()?;
    let key = PrivateKeyDer::from_pem_file(dir.join("leaf.key"))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, key)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Tls { ca: dir.join("ca.pem"), config: Arc::new(config) })
}

pub async fn serve(listener: TcpListener, tls: &Tls, app: Router) {
    let acceptor = tokio_rustls::TlsAcceptor::from(tls.config.clone());
    loop {
        let Ok((stream, _)) = listener.accept().await else { continue };
        let (acceptor, app) = (acceptor.clone(), app.clone());
        tokio::spawn(async move {
            let _ = tunnel(stream, acceptor, app).await;
        });
    }
}

/// One CONNECT: read its head, say yes, then serve HTTP inside the TLS it opens.
async fn tunnel(mut stream: TcpStream, acceptor: tokio_rustls::TlsAcceptor, app: Router) -> Result<()> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0u8; 1];
        if stream.read(&mut byte).await? == 0 || head.len() > 16 * 1024 {
            return Ok(());
        }
        head.push(byte[0]);
    }
    if !head.starts_with(b"CONNECT ") {
        stream.write_all(b"HTTP/1.1 501 Not Implemented\r\ncontent-length: 0\r\n\r\n").await?;
        return Ok(());
    }
    stream.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await?;
    let tls = acceptor.accept(stream).await?;
    hyper::server::conn::http1::Builder::new()
        .serve_connection(TokioIo::new(tls), TowerToHyperService::new(app))
        .await?;
    Ok(())
}

/// Service account keys for the gcp scenario, made fresh for the run: `scanner`,
/// `second`, `revoked` (refused by the fake token endpoint) and `adc` (read through
/// `GOOGLE_APPLICATION_CREDENTIALS`). Readable by the engine's user.
pub fn make_service_accounts(dir: &Path) -> Result<()> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir)?;
    for (name, project) in [("scanner", "harness-prod"), ("second", "harness-second"), ("revoked", "harness-prod"), ("adc", "harness-second")] {
        let pem = dir.join(format!("{name}.pem"));
        openssl(&["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", &pem.display().to_string()], dir)?;
        let key = serde_json::json!({
            "type": "service_account",
            "project_id": project,
            "private_key_id": format!("{name}0000000000000000000000000000000000"),
            "private_key": std::fs::read_to_string(&pem)?,
            "client_email": format!("{name}@{project}.iam.gserviceaccount.com"),
            "client_id": "100000000000000000000",
            "auth_uri": "https://accounts.google.com/o/oauth2/auth",
            "token_uri": "https://oauth2.googleapis.com/token",
            "auth_provider_x509_cert_url": "https://www.googleapis.com/oauth2/v1/certs",
            "universe_domain": "googleapis.com",
        });
        let path = dir.join(format!("{name}.json"));
        std::fs::write(&path, serde_json::to_string_pretty(&key)?)?;
        std::fs::remove_file(&pem)?;
        let mut perms = std::fs::metadata(&path)?.permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o644);
        std::fs::set_permissions(&path, perms)?;
    }
    Ok(())
}
