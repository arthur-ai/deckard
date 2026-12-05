//! A fake Kubernetes API, for the clusters the aws_containers (EKS) and gcp_containers
//! (GKE) connectors read.
//!
//! Both implementations reach a cluster at the endpoint EKS's `DescribeCluster` or GKE's
//! cluster listing names, trusting only the CA that answer carries, so the fake serves
//! HTTPS itself on its own loopback port, with a certificate for `127.0.0.1` signed by a
//! CA made for this run (in `out/k8s-tls/`). The engine's `NO_PROXY` covers 127.0.0.1, so
//! it comes here directly; neither side needs a change.
//!
//! ONE PORT, MANY CLUSTERS. A cluster is a path prefix: the fixtures name an EKS
//! endpoint `${K8S_ENDPOINT}/<cluster>` and a GKE one `${K8S_HOSTPORT}/<cluster>`, and
//! `${K8S_CA}` its CA (base64 PEM, as both APIs carry it). The fake AWS and fake Google
//! fill these in (`fill`) as they answer. So a request for `/<cluster>/apis/apps/v1/deployments`
//! is that cluster's.
//!
//! WHO ASKED. An EKS token is `k8s-aws-v1.` and a presigned STS `GetCallerIdentity` URL,
//! base64url: the fake decodes it and names the access key that signed it, and refuses
//! (401) one that does not sign the `x-k8s-aws-id` header EKS reads the cluster from. A GKE
//! token is the fake Google's (`ya29.harness.<email>`). Anything else is refused 401.
//!
//! FIXTURES live at `fixtures/k8s/<cluster>.json`: an object keyed by resource
//! (`serviceaccounts`, `replicasets`, `deployments`, `statefulsets`, `daemonsets`,
//! `cronjobs`, `jobs`, `pods`), each `{"pages": [...]}` (the fake adds
//! `metadata.continue`, `page-1`, ...) or `{"error": {"status", "message"}}`, answered as
//! a Kubernetes `Status`. A top-level `{"error": ...}` answers every request. A resource
//! with no entry is a miss, which fails the harness.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, bail};
use axum::{
    Router,
    extract::State as AxumState,
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use base64::Engine;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use serde_json::{Value, json};
use tokio::net::TcpListener;

use crate::fake_aws::State;

/// What the fixtures' placeholders are filled with.
struct Placeholders {
    /// `https://127.0.0.1:PORT`.
    endpoint: String,
    /// `127.0.0.1:PORT`.
    hostport: String,
    /// The CA's PEM, base64.
    ca: String,
}

static PLACEHOLDERS: OnceLock<Placeholders> = OnceLock::new();
static ROOT: OnceLock<PathBuf> = OnceLock::new();

/// Fill a fake's answer with where the fake Kubernetes listens and its CA. A no-op until
/// `start` has run (serve mode, which serves no cluster).
pub fn fill(text: String) -> String {
    let Some(p) = PLACEHOLDERS.get() else { return text };
    if !text.contains("${K8S_") {
        return text;
    }
    text.replace("${K8S_ENDPOINT}", &p.endpoint).replace("${K8S_HOSTPORT}", &p.hostport).replace("${K8S_CA}", &p.ca)
}

fn openssl(args: &[&str], dir: &Path) -> Result<()> {
    let status = Command::new("openssl")
        .args(args)
        .current_dir(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("running openssl (needed for the fake Kubernetes' certificate)")?;
    if !status.success() {
        bail!("openssl {} failed", args.join(" "));
    }
    Ok(())
}

/// A CA and a leaf for 127.0.0.1, made fresh into `dir`.
fn make_tls(dir: &Path) -> Result<(String, Arc<rustls::ServerConfig>)> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir)?;
    openssl(&["genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", "ca.key"], dir)?;
    openssl(
        &[
            "req", "-x509", "-new", "-key", "ca.key", "-days", "2", "-subj", "/CN=deckard-harness kubernetes CA",
            "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign",
            "-addext", "subjectKeyIdentifier=hash", "-out", "ca.pem",
        ],
        dir,
    )?;
    openssl(&["genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", "leaf.key"], dir)?;
    openssl(&["req", "-new", "-key", "leaf.key", "-subj", "/CN=kube-apiserver", "-out", "leaf.csr"], dir)?;
    std::fs::write(
        dir.join("leaf.ext"),
        "subjectAltName=IP:127.0.0.1,DNS:localhost\nbasicConstraints=CA:FALSE\n\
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
    let ca = base64::engine::general_purpose::STANDARD.encode(std::fs::read(dir.join("ca.pem"))?);
    let chain: Vec<CertificateDer<'static>> =
        CertificateDer::pem_file_iter(dir.join("leaf.pem"))?.collect::<Result<_, _>>()?;
    let key = PrivateKeyDer::from_pem_file(dir.join("leaf.key"))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, key)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok((ca, Arc::new(config)))
}

/// Serve the fake Kubernetes on a loopback port, answering from `fixtures`.
pub async fn start(tls_dir: &Path, fixtures: PathBuf, state: State) -> Result<String> {
    let (ca, config) = make_tls(tls_dir)?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let hostport = format!("127.0.0.1:{port}");
    let endpoint = format!("https://{hostport}");
    let _ = PLACEHOLDERS.set(Placeholders { endpoint: endpoint.clone(), hostport, ca });
    let _ = ROOT.set(fixtures);
    let app = Router::new().fallback(handle).with_state(state);
    let acceptor = tokio_rustls::TlsAcceptor::from(config);
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { continue };
            let (acceptor, app) = (acceptor.clone(), app.clone());
            tokio::spawn(async move {
                // A client that refuses the certificate just goes away.
                let Ok(tls) = acceptor.accept(stream).await else { return };
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(tls), TowerToHyperService::new(app))
                    .await;
            });
        }
    });
    Ok(endpoint)
}

fn status(code: u16, message: &str) -> Response {
    let reason = match code {
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "NotFound",
        _ => "InternalError",
    };
    (
        StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        [(header::CONTENT_TYPE, "application/json")],
        json!({"kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure", "message": message,
               "reason": reason, "code": code})
        .to_string(),
    )
        .into_response()
}

/// Who a bearer token is: an access key for an EKS token, an email for a GKE one.
fn identity(headers: &HeaderMap) -> Result<String, String> {
    let auth = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let token = auth.strip_prefix("Bearer ").ok_or("no bearer token")?;
    if let Some(email) = token.strip_prefix("ya29.harness.") {
        return Ok(email.to_string());
    }
    let encoded = token.strip_prefix("k8s-aws-v1.").ok_or("not an EKS or Google token")?;
    let url = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(encoded)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .ok_or("an EKS token that is not base64url")?;
    let query = url.split_once('?').map(|(_, q)| q).unwrap_or_default();
    let params: HashMap<String, String> = form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    if params.get("Action").map(String::as_str) != Some("GetCallerIdentity") {
        return Err("an EKS token that is not a GetCallerIdentity URL".into());
    }
    if !params.get("X-Amz-SignedHeaders").is_some_and(|h| h.split(';').any(|h| h == "x-k8s-aws-id")) {
        return Err("an EKS token that does not sign x-k8s-aws-id".into());
    }
    let credential = params.get("X-Amz-Credential").ok_or("an EKS token with no credential")?;
    Ok(credential.split('/').next().unwrap_or_default().to_string())
}

async fn handle(AxumState(state): AxumState<State>, uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path().to_string();
    let query: HashMap<String, String> =
        form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()).into_owned().collect();
    let (cluster, api_path) = path.trim_start_matches('/').split_once('/').unwrap_or((&path, ""));
    let (cluster, api_path) = (cluster.to_string(), format!("/{api_path}"));
    let who = identity(&headers);
    let extra: Vec<&String> = query.keys().filter(|k| *k != "limit" && *k != "continue").collect();
    {
        let mut recorded = state.recorded.lock().unwrap();
        let phase = recorded.phase.clone();
        recorded.calls.entry(phase).or_default().push(format!(
            "k8s {cluster} {} GET {api_path} limit={} continue={}{}",
            who.as_deref().unwrap_or("-"),
            query.get("limit").map(String::as_str).unwrap_or("-"),
            query.get("continue").map(String::as_str).unwrap_or(""),
            if extra.is_empty() { String::new() } else { format!(" other-params={extra:?}") }
        ));
    }
    if let Err(why) = who {
        return status(401, &format!("Unauthorized: {why}"));
    }
    let miss = |line: String| {
        state.recorded.lock().unwrap().misses.push(line.clone());
        status(404, &line)
    };
    let Some(root) = ROOT.get() else { return miss("the fake Kubernetes has no fixtures".into()) };
    let file = root.join(format!("{cluster}.json"));
    let Some(fixture) = std::fs::read_to_string(&file).ok().map(|t| serde_json::from_str::<Value>(&t).expect("fixture is not JSON"))
    else {
        return miss(format!("no Kubernetes fixture {}", file.display()));
    };
    let error = |e: &Value| status(e["status"].as_u64().unwrap_or(500) as u16, e["message"].as_str().unwrap_or_default());
    if let Some(e) = fixture.get("error") {
        return error(e);
    }
    let resource = api_path.rsplit('/').next().unwrap_or_default();
    let Some(entry) = fixture.get(resource) else { return miss(format!("{cluster}: no Kubernetes fixture for {api_path}")) };
    if let Some(e) = entry.get("error") {
        return error(e);
    }
    let pages = entry["pages"].as_array().cloned().unwrap_or_default();
    let page_no: usize =
        query.get("continue").and_then(|t| t.strip_prefix("page-")).and_then(|n| n.parse().ok()).unwrap_or(0);
    let Some(page) = pages.get(page_no) else { return miss(format!("{cluster} {api_path} has no page {page_no}")) };
    if let Some(e) = page.get("error") {
        return error(e);
    }
    let mut body = page.clone();
    if body.get("metadata").is_none() {
        body["metadata"] = json!({"resourceVersion": "1000"});
    }
    if page_no + 1 < pages.len() {
        body["metadata"]["continue"] = json!(format!("page-{}", page_no + 1));
    }
    (StatusCode::OK, [(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}
