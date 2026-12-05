//! How a SIEM connector trusts the server it sends a credential to, and the HTTPS it
//! sends with. Port of `discovery/siem/tls.py`; its docstring is the spec.
//!
//! `full`: issuer and hostname, against the system CAs plus the source's
//! `ca_certificate`. `ca_only`: issuer only, against `ca_certificate` alone. `off`: no
//! check.
//!
//! THE CLIENT is a small HTTP/1.1 one over rustls, one connection per request, because
//! `ca_only` needs a verifier ureq cannot be given. A TLS failure is reported in the
//! words Python's `requests` uses (`HTTPSConnectionPool(...): Max retries exceeded ...
//! (Caused by SSLError(SSLCertVerificationError(1, '[SSL: CERTIFICATE_VERIFY_FAILED]
//! ...')))`), so the scan's error reads as the engine's.
//!
//! DIFFERENCES. No proxy is used. A TLS failure other than an unknown issuer, a name
//! mismatch or an expired certificate is reported in rustls's words.

use std::{
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::Arc,
    time::Duration,
};

use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, Error as TlsError, RootCertStore, SignatureScheme,
    client::{
        WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    pki_types::{CertificateDer, ServerName, UnixTime, pem::PemObject},
};

use deckard_core::scan::ScanError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verification {
    Full,
    CaOnly,
    Off,
}

/// `parse_tls_verification`.
pub fn parse_verification(raw: Option<&String>, label: &str) -> Result<Verification, ScanError> {
    let value = deckard_core::py::strip(raw.map(String::as_str).unwrap_or_default()).to_lowercase();
    match value.as_str() {
        "" | "full" => Ok(Verification::Full),
        "ca_only" => Ok(Verification::CaOnly),
        "off" => Ok(Verification::Off),
        _ => Err(ScanError::Configuration(format!(
            "{label} source's tls_verification is {}; expected one of full, ca_only, off.",
            deckard_core::py::repr(&value)
        ))),
    }
}

/// `normalize_pem`: each PEM block re-wrapped at 64 columns.
pub fn normalize_pem(text: &str) -> String {
    let block = fancy_regex::Regex::new(r"(?s)-----BEGIN ([A-Z0-9 ]+)-----(.*?)-----END \1-----").unwrap();
    let mut out = String::new();
    for c in block.captures_iter(text).flatten() {
        let label = &c[1];
        let b64: String = c[2].split(deckard_core::py::is_space).collect();
        let lines: Vec<String> =
            b64.as_bytes().chunks(64).map(|l| String::from_utf8_lossy(l).into_owned()).collect();
        out.push_str(&format!("-----BEGIN {label}-----\n{}\n-----END {label}-----\n", lines.join("\n")));
    }
    if out.is_empty() { text.to_string() } else { out }
}

/// Issuer checked, name not: `ca_only`.
#[derive(Debug)]
struct IssuerOnly(Arc<WebPkiServerVerifier>);

impl ServerCertVerifier for IssuerOnly {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        match self.0.verify_server_cert(end_entity, intermediates, server_name, ocsp, now) {
            Err(TlsError::InvalidCertificate(
                CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
            )) => Ok(ServerCertVerified::assertion()),
            other => other,
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        self.0.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        self.0.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_verify_schemes()
    }
}

/// Nothing checked: `off`.
#[derive(Debug)]
struct Unchecked(Vec<SignatureScheme>);

impl ServerCertVerifier for Unchecked {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.clone()
    }
}

/// A failed request, by the `requests` exception it stands for.
#[derive(Debug)]
pub enum HttpError {
    /// `requests.exceptions.SSLError`, its text.
    Tls(String),
    /// `requests.ConnectionError` or `requests.Timeout`, its text.
    Connection(String),
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<String> {
        let values: Vec<&str> =
            self.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str()).collect();
        (!values.is_empty()).then(|| values.join(", "))
    }

    pub fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

/// `tls_session`: an HTTPS client trusting the server as the source says.
pub struct Client {
    config: Arc<ClientConfig>,
    connect_timeout: Duration,
    read_timeout: Duration,
}

#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

impl Client {
    pub fn new(
        ca_certificate: Option<&str>,
        mode: Verification,
        label: &str,
        connect_timeout: Duration,
        read_timeout: Duration,
    ) -> Result<Self, ScanError> {
        if mode == Verification::CaOnly && ca_certificate.is_none() {
            return Err(ScanError::Configuration(format!(
                "{label} source's tls_verification is ca_only, which trusts the source's ca_certificate and nothing else, but it has no ca_certificate."
            )));
        }
        let mut roots = RootCertStore::empty();
        if mode == Verification::Full {
            for cert in rustls_native_certs::load_native_certs().certs {
                let _ = roots.add(cert);
            }
            if roots.is_empty() {
                roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            }
        }
        if let Some(pem) = ca_certificate.filter(|_| mode != Verification::Off) {
            let certs: Vec<CertificateDer<'static>> =
                CertificateDer::pem_slice_iter(normalize_pem(pem).as_bytes()).filter_map(Result::ok).collect();
            if certs.is_empty() {
                return Err(ScanError::Configuration(format!(
                    "{label} source's ca_certificate is not a PEM certificate: no start line: cadata does not contain a certificate (_ssl.c:4290)"
                )));
            }
            for cert in certs {
                roots.add(cert).map_err(|e| {
                    ScanError::Configuration(format!("{label} source's ca_certificate is not a PEM certificate: {e}"))
                })?;
            }
        }
        let builder = ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(|e| ScanError::other("SSLError", e.to_string()))?;
        let config = match mode {
            Verification::Full => builder.with_root_certificates(roots).with_no_client_auth(),
            Verification::CaOnly => {
                let inner = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider())
                    .build()
                    .map_err(|e| ScanError::other("SSLError", e.to_string()))?;
                builder.dangerous().with_custom_certificate_verifier(Arc::new(IssuerOnly(inner))).with_no_client_auth()
            }
            Verification::Off => builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(Unchecked(
                    provider().signature_verification_algorithms.supported_schemes(),
                )))
                .with_no_client_auth(),
        };
        Ok(Client { config: Arc::new(config), connect_timeout, read_timeout })
    }

    /// One request. `url` is `https://host[:port]/path[?query]`; redirects are not
    /// followed.
    pub fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<(&str, Vec<u8>)>,
    ) -> Result<Response, HttpError> {
        let rest = url.strip_prefix("https://").unwrap_or(url);
        let split = rest.find('/').unwrap_or(rest.len());
        let (authority, path) = (&rest[..split], if split < rest.len() { &rest[split..] } else { "/" });
        let (host, port) = split_host_port(authority);
        let pool = format!("HTTPSConnectionPool(host={}, port={port})", deckard_core::py::repr(&host));
        let connection = |e: String| HttpError::Connection(format!("{pool}: Max retries exceeded with url: {path} ({e})"));
        let addr = (host.as_str(), port)
            .to_socket_addrs()
            .map_err(|e| connection(format!("Caused by NameResolutionError({e})")))?
            .next()
            .ok_or_else(|| connection("Caused by NameResolutionError(no address)".into()))?;
        let tcp = TcpStream::connect_timeout(&addr, self.connect_timeout)
            .map_err(|e| connection(format!("Caused by NewConnectionError(Failed to establish a new connection: {e})")))?;
        let _ = tcp.set_read_timeout(Some(self.read_timeout));
        let _ = tcp.set_write_timeout(Some(self.read_timeout));
        let name = ServerName::try_from(host.clone()).map_err(|e| HttpError::Tls(format!("{pool}: {e}")))?;
        let conn = rustls::ClientConnection::new(self.config.clone(), name)
            .map_err(|e| HttpError::Tls(format!("{pool}: {e}")))?;
        let mut stream = rustls::StreamOwned::new(conn, tcp);
        let host_header = if port == 443 { host.clone() } else { format!("{authority}") };
        let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\nUser-Agent: deckard\r\nAccept-Encoding: identity\r\n");
        for (k, v) in headers {
            request.push_str(&format!("{k}: {v}\r\n"));
        }
        let payload = match &body {
            Some((content_type, bytes)) => {
                request.push_str(&format!("Content-Type: {content_type}\r\nContent-Length: {}\r\n", bytes.len()));
                bytes.as_slice()
            }
            None => {
                if method == "POST" {
                    request.push_str("Content-Length: 0\r\n");
                }
                &[][..]
            }
        };
        request.push_str("\r\n");
        let tls_failure = |e: &std::io::Error| -> Option<HttpError> {
            let inner = e.get_ref()?.downcast_ref::<TlsError>()?;
            Some(HttpError::Tls(format!(
                "{pool}: Max retries exceeded with url: {path} (Caused by SSLError({}))",
                python_ssl_error(inner, &host)
            )))
        };
        let write = stream.write_all(request.as_bytes()).and_then(|_| stream.write_all(payload));
        if let Err(e) = write {
            return Err(tls_failure(&e).unwrap_or_else(|| connection(format!("Caused by ProtocolError('Connection aborted.', {e})"))));
        }
        let mut raw = Vec::new();
        let mut chunk = [0u8; 16384];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => raw.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof && !raw.is_empty() => break,
                Err(e) => {
                    if let Some(tls) = tls_failure(&e) {
                        return Err(tls);
                    }
                    if raw.is_empty() {
                        return Err(connection(format!("Caused by ProtocolError('Connection aborted.', {e})")));
                    }
                    break;
                }
            }
        }
        parse_response(&raw).ok_or_else(|| connection("Caused by ProtocolError('Connection aborted.', BadStatusLine)".into()))
    }
}

fn split_host_port(authority: &str) -> (String, u16) {
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, after) = rest.split_once(']').unwrap_or((rest, ""));
        let port = after.strip_prefix(':').and_then(|p| p.parse().ok()).unwrap_or(443);
        return (host.to_lowercase(), port);
    }
    match authority.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() => (h.to_lowercase(), p.parse().unwrap_or(443)),
        Some((h, _)) => (h.to_lowercase(), 443),
        None => (authority.to_lowercase(), 443),
    }
}

/// OpenSSL's words for a certificate rustls refused, as Python's `ssl` reports them.
fn python_ssl_error(e: &TlsError, host: &str) -> String {
    let verify = |reason: &str| {
        let text = format!("[SSL: CERTIFICATE_VERIFY_FAILED] certificate verify failed: {reason} (_ssl.c:1035)");
        format!("SSLCertVerificationError(1, {})", deckard_core::py::repr(&text))
    };
    match e {
        TlsError::InvalidCertificate(CertificateError::UnknownIssuer) => verify("unable to get local issuer certificate"),
        TlsError::InvalidCertificate(CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. }) => {
            if host.parse::<std::net::IpAddr>().is_ok() {
                verify(&format!("IP address mismatch, certificate is not valid for '{host}'."))
            } else {
                verify(&format!("Hostname mismatch, certificate is not valid for '{host}'."))
            }
        }
        TlsError::InvalidCertificate(CertificateError::Expired | CertificateError::ExpiredContext { .. }) => {
            verify("certificate has expired")
        }
        other => format!("SSLError(1, '{other}')"),
    }
}

fn parse_response(raw: &[u8]) -> Option<Response> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..end]).ok()?;
    let mut lines = head.split("\r\n");
    let status: u16 = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
        .collect();
    let rest = &raw[end + 4..];
    let chunked = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked"));
    let body = if chunked {
        let mut out = Vec::new();
        let mut at = 0;
        loop {
            let line_end = at + rest[at..].windows(2).position(|w| w == b"\r\n")?;
            let size_text = std::str::from_utf8(&rest[at..line_end]).ok()?;
            let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
            at = line_end + 2;
            if size == 0 {
                break;
            }
            out.extend_from_slice(rest.get(at..at + size)?);
            at += size + 2;
        }
        out
    } else if let Some(length) =
        headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.parse::<usize>().ok())
    {
        rest.get(..length)?.to_vec()
    } else {
        rest.to_vec()
    };
    Some(Response { status, headers, body })
}

/// `address_problem`: what is wrong with `url` as an address to send to.
pub fn address_problem(url: &str) -> Option<&'static str> {
    let invalid = Some("is not a valid address: its host or port cannot be parsed");
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let hostport = match authority.rsplit_once('@') {
        Some((_, h)) => h,
        None => authority,
    };
    let (host, port) = if let Some(r) = hostport.strip_prefix('[') {
        match r.split_once(']') {
            Some((h, after)) => (h, after.strip_prefix(':')),
            None => return invalid,
        }
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (hostport, None),
        }
    };
    if host.is_empty() {
        return invalid;
    }
    if let Some(p) = port.filter(|p| !p.is_empty())
        && (!p.bytes().all(|b| b.is_ascii_digit()) || p.parse::<u32>().map_or(true, |n| n > 65535))
    {
        return invalid;
    }
    if !hostport.starts_with('[') && host.split('.').any(|label| label.is_empty() || label.len() > 63) {
        return invalid;
    }
    if authority.contains('@') {
        return Some("must not contain a username or password");
    }
    None
}

/// `urlsplit(url)`: (lowercased host, port, path, query).
pub fn split_url(url: &str) -> (String, Option<u16>, String, String) {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let rest = rest.split('#').next().unwrap_or_default();
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = rest[..end].rsplit_once('@').map(|(_, h)| h).unwrap_or(&rest[..end]);
    let after = &rest[end..];
    let (path, query) = after.split_once('?').unwrap_or((after, ""));
    let (host, port) = if let Some(r) = authority.strip_prefix('[') {
        let (h, a) = r.split_once(']').unwrap_or((r, ""));
        (h.to_string(), a.strip_prefix(':').and_then(|p| p.parse().ok()))
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), p.parse().ok()),
            None => (authority.to_string(), None),
        }
    };
    (host.to_lowercase(), port, path.to_string(), query.to_string())
}
