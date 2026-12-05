//! The HTTPS the fake Splunk and the fake Elasticsearch are served over, with a CA made
//! for the run, unrelated to the proxy's: the engine trusts it only through a source's
//! own `ca_certificate`, as a customer's private CA would be.
//!
//! Two listeners on loopback, one router (`/services/...` is Splunk, `/_query` is
//! Elasticsearch):
//! - NAMED: a certificate for `127.0.0.1` and `localhost`, so `full` passes with the CA.
//! - NONAME: a certificate for `siem.invalid` only, as Splunk's default certificate
//!   names no reachable host, so `full` fails on the name and `ca_only` passes.
//!
//! Written to `out/siem-tls/`: `ca.pem`, and `ca-oneline.pem`, the same CA with its line
//! breaks turned into spaces, as a pasted field can lose them.

use std::{path::Path, process::Command, process::Stdio, sync::Arc};

use anyhow::{Context, Result, bail};
use axum::{
    Router,
    body::Bytes,
    http::{HeaderMap, Method, Uri},
    response::Response,
};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use tokio::net::TcpListener;

use crate::fake_aws::State;

fn openssl(args: &[&str], dir: &Path) -> Result<()> {
    let status = Command::new("openssl")
        .args(args)
        .current_dir(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("running openssl (needed to make the fake SIEMs' certificates)")?;
    if !status.success() {
        bail!("openssl {} failed", args.join(" "));
    }
    Ok(())
}

fn leaf(dir: &Path, name: &str, san: &str) -> Result<Arc<rustls::ServerConfig>> {
    let key = format!("{name}.key");
    let csr = format!("{name}.csr");
    let ext = format!("{name}.ext");
    let pem = format!("{name}.pem");
    openssl(&["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", &key], dir)?;
    openssl(&["req", "-new", "-key", &key, "-subj", &format!("/CN={name}"), "-out", &csr], dir)?;
    std::fs::write(
        dir.join(&ext),
        format!(
            "subjectAltName={san}\nbasicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\n\
             extendedKeyUsage=serverAuth\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n"
        ),
    )?;
    openssl(
        &["x509", "-req", "-in", &csr, "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-days", "2", "-extfile", &ext, "-out", &pem],
        dir,
    )?;
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(dir.join(&pem))?.collect::<Result<_, _>>()?;
    let key = PrivateKeyDer::from_pem_file(dir.join(&key))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, key)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// The CA and the two server configs: (named, noname).
pub fn make(dir: &Path) -> Result<(Arc<rustls::ServerConfig>, Arc<rustls::ServerConfig>)> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir)?;
    openssl(&["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", "ca.key"], dir)?;
    openssl(
        &[
            "req", "-x509", "-new", "-key", "ca.key", "-days", "2", "-subj", "/CN=deckard-harness SIEM CA", "-addext",
            "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign", "-addext",
            "subjectKeyIdentifier=hash", "-out", "ca.pem",
        ],
        dir,
    )?;
    let named = leaf(dir, "named", "IP:127.0.0.1,DNS:localhost")?;
    let noname = leaf(dir, "noname", "DNS:siem.invalid")?;
    let ca = std::fs::read_to_string(dir.join("ca.pem"))?;
    std::fs::write(dir.join("ca-oneline.pem"), ca.replace('\n', " "))?;
    for file in ["ca.pem", "ca-oneline.pem"] {
        let mut perms = std::fs::metadata(dir.join(file))?.permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o644);
        std::fs::set_permissions(dir.join(file), perms)?;
    }
    let mut perms = std::fs::metadata(dir)?.permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
    std::fs::set_permissions(dir, perms)?;
    Ok((named, noname))
}

pub fn router(state: State) -> Router {
    Router::new().fallback(dispatch).with_state(state)
}

async fn dispatch(
    axum::extract::State(state): axum::extract::State<State>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if uri.path().starts_with("/services/") {
        crate::fake_splunk::handle(state, method, uri, headers, body).await
    } else {
        crate::fake_elastic::handle(state, method, uri, headers, body).await
    }
}

/// Serve `app` over TLS on `listener` until the harness exits.
pub async fn serve(listener: TcpListener, config: Arc<rustls::ServerConfig>, app: Router) {
    let acceptor = tokio_rustls::TlsAcceptor::from(config);
    loop {
        let Ok((stream, _)) = listener.accept().await else { continue };
        let (acceptor, app) = (acceptor.clone(), app.clone());
        tokio::spawn(async move {
            // A client that refuses the certificate ends the handshake: nothing to serve.
            let Ok(tls) = acceptor.accept(stream).await else { return };
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(tls), TowerToHyperService::new(app))
                .await;
        });
    }
}
