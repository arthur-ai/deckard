//! How an HTTP destination is trusted: `discovery/siem/tls.py`'s three modes, for ureq.
//!
//! `full` with no `ca_certificate` and `off` are ureq's own TLS settings. `full` with a
//! `ca_certificate` (Mozilla's roots plus it) and `ca_only` (it alone, the hostname not
//! checked) need a rustls config ureq cannot express, so they go through a connector of
//! our own in ureq's chain: TCP, then an HTTPS proxy's CONNECT, then this TLS.

use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Duration;

use regex::Regex;
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, SignatureScheme, StreamOwned};
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{
    Buffers, ConnectProxyConnector, ConnectionDetails, Connector, Either, LazyBuffers, NextTimeout, TcpConnector, Transport,
    TransportAdapter,
};

use crate::destination::{Http, TlsVerification};

/// `normalize_pem`: each PEM block re-wrapped, however many line breaks it lost.
pub fn normalize_pem(text: &str) -> String {
    let block = Regex::new(r"(?s)-----BEGIN ([A-Z0-9 ]+)-----(.*?)-----END ([A-Z0-9 ]+)-----").unwrap();
    let mut out = String::new();
    for c in block.captures_iter(text) {
        if c[1] != c[3] {
            continue;
        }
        let b64: String = c[2].split_whitespace().collect();
        let lines: Vec<&str> = b64.as_bytes().chunks(64).map(|l| std::str::from_utf8(l).unwrap_or_default()).collect();
        out.push_str(&format!("-----BEGIN {}-----\n{}\n-----END {}-----\n", &c[1], lines.join("\n"), &c[1]));
    }
    if out.is_empty() { text.to_string() } else { out }
}

/// The certificates in a `ca_certificate`, or why it is not one.
pub fn certificates(text: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    let pem = normalize_pem(text);
    let certs: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(pem.as_bytes()).collect::<Result<_, _>>().map_err(|e| format!("{e:?}"))?;
    if certs.is_empty() {
        return Err("no certificate".into());
    }
    let mut store = RootCertStore::empty();
    for c in &certs {
        store.add(c.clone()).map_err(|e| e.to_string())?;
    }
    Ok(certs)
}

/// An agent for one destination: no redirects, statuses as answers, its timeout, its
/// trust.
pub fn agent(http: &Http) -> Result<ureq::Agent, String> {
    let timeout = Duration::from_secs_f64(http.timeout_seconds);
    let builder = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(timeout))
        .timeout_recv_response(Some(timeout))
        .timeout_recv_body(Some(timeout))
        .timeout_send_body(Some(timeout));
    let ca = http.ca_certificate.as_deref().filter(|c| !c.is_empty());
    match (http.tls_verification, ca) {
        (TlsVerification::Off, _) => {
            let tls = ureq::tls::TlsConfig::builder().disable_verification(true).build();
            Ok(builder.tls_config(tls).build().new_agent())
        }
        (TlsVerification::Full, None) => Ok(builder.build().new_agent()),
        (mode, ca) => {
            let certs = certificates(ca.unwrap_or_default())?;
            let mut roots = RootCertStore::empty();
            if mode == TlsVerification::Full {
                roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            }
            for c in certs {
                roots.add(c).map_err(|e| e.to_string())?;
            }
            #[allow(deprecated)]
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let inner = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
                .build()
                .map_err(|e| e.to_string())?;
            let verifier: Arc<dyn ServerCertVerifier> =
                if mode == TlsVerification::CaOnly { Arc::new(IssuerOnly(inner)) } else { inner };
            let config = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| e.to_string())?
                .dangerous()
                .with_custom_certificate_verifier(verifier)
                .with_no_client_auth();
            let connector = ().chain(TcpConnector::default()).chain(ConnectProxyConnector::default()).chain(Tls(Arc::new(config)));
            Ok(ureq::Agent::with_parts(builder.build(), connector, DefaultResolver::default()))
        }
    }
}

/// `ca_only`: the chain must lead to the CA; the name it was issued for is not checked.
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
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self.0.verify_server_cert(end_entity, intermediates, server_name, ocsp, now) {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::NotValidForName | rustls::CertificateError::NotValidForNameContext { .. },
            )) => Ok(ServerCertVerified::assertion()),
            other => other,
        }
    }

    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls12_signature(m, c, d)
    }

    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls13_signature(m, c, d)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_verify_schemes()
    }
}

/// TLS with our own rustls config, in ureq's connector chain.
#[derive(Debug)]
struct Tls(Arc<ClientConfig>);

impl<In: Transport> Connector<In> for Tls {
    type Out = Either<In, TlsTransport>;

    fn connect(&self, details: &ConnectionDetails, chained: Option<In>) -> Result<Option<Self::Out>, ureq::Error> {
        let Some(transport) = chained else { return Ok(None) };
        if details.uri.scheme_str() != Some("https") || transport.is_tls() {
            return Ok(Some(Either::A(transport)));
        }
        let host = details.uri.host().unwrap_or_default().trim_start_matches('[').trim_end_matches(']').to_string();
        let name = ServerName::try_from(host).map_err(|_| ureq::Error::Tls("invalid server name"))?;
        let mut conn = ClientConnection::new(self.0.clone(), name).map_err(|_| ureq::Error::Tls("could not start TLS"))?;
        let mut sock = TransportAdapter::new(transport.boxed(), details.current_time.clone());
        sock.set_timeout(details.timeout);
        conn.complete_io(&mut sock).map_err(ureq::Error::Io)?;
        let buffers = LazyBuffers::new(details.config.input_buffer_size(), details.config.output_buffer_size());
        Ok(Some(Either::B(TlsTransport { buffers, stream: StreamOwned { conn, sock } })))
    }
}

struct TlsTransport {
    buffers: LazyBuffers,
    stream: StreamOwned<ClientConnection, TransportAdapter>,
}

impl std::fmt::Debug for TlsTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsTransport").finish()
    }
}

impl Transport for TlsTransport {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        self.stream.get_mut().set_timeout(timeout);
        let output = &self.buffers.output()[..amount];
        self.stream.write_all(output)?;
        Ok(())
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        self.stream.get_mut().set_timeout(timeout);
        let input = self.buffers.input_append_buf();
        let amount = self.stream.read(input)?;
        self.buffers.input_appended(amount);
        Ok(amount > 0)
    }

    fn is_open(&mut self) -> bool {
        self.stream.get_mut().get_mut().is_open()
    }

    fn is_tls(&self) -> bool {
        true
    }
}
