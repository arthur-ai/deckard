//! A Google Cloud source's credentials: a pasted service account key, or the user's own.
//! Port of `discovery/gcp_credentials.py`, plus the parts of google-auth it relies on:
//! minting an access token from a service account key (a signed JWT exchanged at the
//! key's `token_uri`), and Application Default Credentials.
//!
//! THE KEY IS LOADED AS A SERVICE ACCOUNT AND NOTHING ELSE, as upstream: no external
//! account config, which can name an executable or a file on this machine.
//!
//! A KEYLESS SOURCE USES ADC ONLY WHERE THE ENGINE OPTS IN (the vendor's environment
//! variable, or the desktop app's `ambient::allow_own_identity`). ADC is looked for as
//! `google.auth.default` looks: `GOOGLE_APPLICATION_CREDENTIALS`, then gcloud's
//! `application_default_credentials.json` (a service account or an `authorized_user`
//! login), then the metadata server of a Google Cloud VM. NOT PORTED: external account
//! and impersonated credentials in an ADC file, which are refused by name.
//!
//! A REFUSED CREDENTIAL IS 401, WHATEVER THE WIRE SAID: a token endpoint answering a
//! non-retryable error (google-auth's `RefreshError`) fails the scan as
//! `authentication_failed`, with google-auth's own message.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use deckard_core::scan::ScanError;
use serde_json::{Value, json};

use crate::google_http::{self, Http, PyJson};

pub const SERVICE_ACCOUNT_KEY_FIELD: &str = "service_account_key";
pub const CLOUD_PLATFORM_SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";
const DEFAULT_TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
const JWT_GRANT: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";
const METADATA_HOST: &str = "http://metadata.google.internal";
/// google-auth's message when no ADC is found.
const NO_ADC: &str = "Your default credentials were not found. To set up Application Default Credentials, see \
                      https://cloud.google.com/docs/authentication/external/set-up-adc for more information.";

/// Where a token comes from.
#[derive(Clone)]
pub enum Credentials {
    ServiceAccount(ServiceAccount),
    /// A gcloud login: `authorized_user` in an ADC file.
    User { client_id: String, client_secret: String, refresh_token: String, token_uri: String, quota_project: Option<String> },
    /// The metadata server of the VM this runs on.
    Metadata,
}

#[derive(Clone)]
pub struct ServiceAccount {
    pub client_email: String,
    private_key_der: Vec<u8>,
    private_key_id: Option<String>,
    token_uri: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Credentials::ServiceAccount(sa) => write!(f, "ServiceAccount({})", sa.client_email),
            Credentials::User { .. } => f.write_str("User"),
            Credentials::Metadata => f.write_str("Metadata"),
        }
    }
}

/// `adc_allowed`: the operator opted in, by the vendor's variable or for this process.
pub fn adc_allowed(env_var: &str) -> bool {
    deckard_core::ambient::allowed(env_var)
}

/// `service_account_credentials`: the source's service account, or None to use ADC
/// (only when the engine opted in).
pub fn service_account_credentials(
    credentials: &BTreeMap<String, String>,
    source: &str,
    allow_adc_env_var: &str,
) -> Result<Option<Credentials>, ScanError> {
    let field = SERVICE_ACCOUNT_KEY_FIELD;
    let raw = credentials.get(field).map(|v| v.trim()).unwrap_or_default();
    if raw.is_empty() {
        if adc_allowed(allow_adc_env_var) {
            return Ok(None);
        }
        return Err(ScanError::Configuration(format!(
            "{source} has no '{field}'. Paste a service account JSON key into the source, or set \
             {allow_adc_env_var}=true on this engine to use its Application Default Credentials."
        )));
    }
    // Python's `json.loads` decides what is valid, and where it says the problem is.
    if let Err(e) = deckard_core::pyjson::loads(raw.as_bytes()) {
        let at = regex::Regex::new(r"line (\d+) column (\d+)").unwrap();
        let (line, column) = at.captures(&e).map_or(("1".into(), "1".into()), |c| (c[1].to_string(), c[2].to_string()));
        return Err(ScanError::Configuration(format!(
            "{source}'s '{field}' is not valid JSON (line {line}, column {column}). Paste the whole key file."
        )));
    }
    let info: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
    if info.get("type").and_then(Value::as_str) != Some("service_account") {
        return Err(ScanError::Configuration(format!(
            "{source}'s '{field}' is not a service account key: expected a JSON object with \"type\": \
             \"service_account\"."
        )));
    }
    service_account_from_info(&info)
        .map(|sa| Some(Credentials::ServiceAccount(sa)))
        .map_err(|e| ScanError::Configuration(format!("{source}'s '{field}' could not be loaded: {e}")))
}

/// `from_service_account_info`: google-auth's checks, with its messages.
fn service_account_from_info(info: &Value) -> Result<ServiceAccount, String> {
    let missing: Vec<&str> =
        ["client_email", "token_uri"].into_iter().filter(|k| info.get(*k).and_then(Value::as_str).is_none()).collect();
    if !missing.is_empty() {
        return Err(format!(
            "Service account info was not in the expected format, missing fields {}.",
            missing.join(", ")
        ));
    }
    let Some(pem) = info.get("private_key").and_then(Value::as_str) else {
        return Err("The private_key field was not found in the service account info.".into());
    };
    let der = pem_to_der(pem).ok_or("No key could be detected.")?;
    if ring::signature::RsaKeyPair::from_pkcs8(&der).is_err() {
        return Err("No key could be detected.".into());
    }
    Ok(ServiceAccount {
        client_email: info["client_email"].as_str().unwrap_or_default().to_string(),
        private_key_der: der,
        private_key_id: info.get("private_key_id").and_then(Value::as_str).map(String::from),
        token_uri: info["token_uri"].as_str().unwrap_or(DEFAULT_TOKEN_URI).to_string(),
    })
}

fn pem_to_der(pem: &str) -> Option<Vec<u8>> {
    let body: String = pem
        .lines()
        .map(str::trim)
        .skip_while(|l| !l.starts_with("-----BEGIN"))
        .skip(1)
        .take_while(|l| !l.starts_with("-----END"))
        .collect();
    STANDARD.decode(body).ok()
}

/// `google.auth.default(scopes=[cloud-platform])`.
pub fn application_default(http: &Http) -> Result<Credentials, ScanError> {
    let default_error = |message: String| ScanError::other("DefaultCredentialsError", message);
    if let Some(path) = std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS").filter(|p| !p.is_empty()) {
        let path = PathBuf::from(path);
        if !path.exists() {
            return Err(default_error(format!(
                "File {} was not found.",
                path.display()
            )));
        }
        return from_adc_file(&path).map_err(default_error);
    }
    if let Some(path) = gcloud_adc_path().filter(|p| p.exists()) {
        return from_adc_file(&path).map_err(default_error);
    }
    if http.metadata_reachable(METADATA_HOST) {
        return Ok(Credentials::Metadata);
    }
    Err(default_error(NO_ADC.to_string()))
}

/// gcloud's well-known file: `$CLOUDSDK_CONFIG` or `~/.config/gcloud`.
fn gcloud_adc_path() -> Option<PathBuf> {
    let dir = match std::env::var_os("CLOUDSDK_CONFIG").filter(|d| !d.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".config").join("gcloud"),
    };
    Some(dir.join("application_default_credentials.json"))
}

fn from_adc_file(path: &std::path::Path) -> Result<Credentials, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("File {} is not a valid json file. {e}", path.display()))?;
    let info: Value =
        serde_json::from_str(&text).map_err(|e| format!("File {} is not a valid json file. {e}", path.display()))?;
    match info.get("type").and_then(Value::as_str) {
        Some("service_account") => service_account_from_info(&info)
            .map(Credentials::ServiceAccount)
            .map_err(|e| format!("Failed to load service account credentials from {}: {e}", path.display())),
        Some("authorized_user") => {
            let get = |k: &str| info.get(k).and_then(Value::as_str).map(String::from);
            match (get("client_id"), get("client_secret"), get("refresh_token")) {
                (Some(client_id), Some(client_secret), Some(refresh_token)) => Ok(Credentials::User {
                    client_id,
                    client_secret,
                    refresh_token,
                    token_uri: get("token_uri").unwrap_or_else(|| DEFAULT_TOKEN_URI.into()),
                    quota_project: get("quota_project_id"),
                }),
                _ => Err(format!("Failed to load authorized user credentials from {}", path.display())),
            }
        }
        Some(other) => Err(format!(
            "The file {} does not have a valid type. Type is {other}, expected one of ('authorized_user', \
             'service_account'). (This build does not run {other} credentials.)",
            path.display()
        )),
        None => Err(format!(
            "The file {} does not have a valid type. Type is None, expected one of ('authorized_user', \
             'service_account').",
            path.display()
        )),
    }
}

/// An access token, and the headers a call with it carries.
pub struct Token {
    pub access_token: String,
    pub quota_project: Option<String>,
}

impl Credentials {
    pub fn describe(&self) -> &'static str {
        match self {
            Credentials::ServiceAccount(_) => "the source's service account key",
            _ => "Application Default Credentials",
        }
    }

    /// `credentials.refresh(request)`. A refusal is a `RefreshError` carrying 401 when
    /// it is not retryable (`mark_refused_credential`).
    pub fn token(&self, http: &Http) -> Result<Token, ScanError> {
        self.token_with_scopes(http, &[CLOUD_PLATFORM_SCOPE])
    }

    /// `token`, for a credential made with `scopes` rather than cloud-platform.
    pub fn token_with_scopes(&self, http: &Http, scopes: &[&str]) -> Result<Token, ScanError> {
        match self {
            Credentials::ServiceAccount(sa) => {
                let assertion = sa.assertion(&scopes.join(" ")).map_err(|e| ScanError::other("RefreshError", e))?;
                let body = form(&[("grant_type", JWT_GRANT), ("assertion", &assertion)]);
                token_request(http, &sa.token_uri, &body).map(|t| Token { access_token: t, quota_project: None })
            }
            Credentials::User { client_id, client_secret, refresh_token, token_uri, quota_project } => {
                let body = form(&[
                    ("grant_type", "refresh_token"),
                    ("client_id", client_id),
                    ("client_secret", client_secret),
                    ("refresh_token", refresh_token),
                ]);
                token_request(http, token_uri, &body)
                    .map(|t| Token { access_token: t, quota_project: quota_project.clone() })
            }
            Credentials::Metadata => {
                let url = format!(
                    "{METADATA_HOST}/computeMetadata/v1/instance/service-accounts/default/token?scopes={}",
                    google_http::encode(&scopes.join(","))
                );
                let response = http
                    .get(&url, &[("Metadata-Flavor", "Google")])
                    .map_err(|e| ScanError::other("TransportError", e))?;
                if response.status != 200 {
                    return Err(ScanError::other(
                        "RefreshError",
                        format!("Failed to retrieve {url} from the Google Compute Engine metadata service. Status: {}", response.status),
                    ));
                }
                let v: Value = serde_json::from_str(&response.body).map_err(|e| ScanError::other("RefreshError", e.to_string()))?;
                Ok(Token { access_token: v["access_token"].as_str().unwrap_or_default().into(), quota_project: None })
            }
        }
    }
}

impl ServiceAccount {
    /// The signed JWT google-auth exchanges for a token.
    fn assertion(&self, scope: &str) -> Result<String, String> {
        let now = chrono::Utc::now().timestamp();
        let mut header = json!({"typ": "JWT", "alg": "RS256"});
        if let Some(kid) = &self.private_key_id {
            header["kid"] = json!(kid);
        }
        let claims = json!({
            "iat": now,
            "exp": now + 3600,
            "iss": self.client_email,
            "aud": self.token_uri,
            "scope": scope,
        });
        let signing_input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let key = ring::signature::RsaKeyPair::from_pkcs8(&self.private_key_der).map_err(|e| e.to_string())?;
        let mut signature = vec![0; key.public().modulus_len()];
        key.sign(&ring::signature::RSA_PKCS1_SHA256, &ring::rand::SystemRandom::new(), signing_input.as_bytes(), &mut signature)
            .map_err(|e| e.to_string())?;
        Ok(format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(signature)))
    }
}

fn form(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{k}={}", google_http::encode(v))).collect::<Vec<_>>().join("&")
}

/// `_token_endpoint_request`: the access token, or google-auth's `RefreshError`.
fn token_request(http: &Http, uri: &str, body: &str) -> Result<String, ScanError> {
    // google-auth retries a retryable answer twice more.
    let mut attempt = 0;
    loop {
        attempt += 1;
        let response = http
            .post(uri, "application/x-www-form-urlencoded", body, &[])
            .map_err(|e| ScanError::other("TransportError", e))?;
        if response.status == 200 {
            let data: Value = serde_json::from_str(&response.body)
                .map_err(|_| ScanError::other("RefreshError", format!("No access token in response. {}", response.body)))?;
            return match data.get("access_token").and_then(Value::as_str) {
                Some(token) => Ok(token.to_string()),
                None => Err(ScanError::other("RefreshError", format!("No access token in response. {}", py_dict(&response.body)))),
            };
        }
        let data: Option<Value> = serde_json::from_str(&response.body).ok();
        let retryable = can_retry(response.status, data.as_ref());
        if retryable && attempt < 3 {
            std::thread::sleep(Duration::from_millis(200 * attempt));
            continue;
        }
        return Err(refresh_error(&response.body, data.as_ref(), retryable));
    }
}

/// `_can_retry`.
fn can_retry(status: u16, data: Option<&Value>) -> bool {
    if [500, 502, 503, 504, 408, 429].contains(&status) {
        return true;
    }
    let text = |k: &str| data.and_then(|d| d.get(k)).and_then(Value::as_str).unwrap_or_default();
    ["internal_failure", "server_error", "temporarily_unavailable"]
        .iter()
        .any(|e| text("error") == *e || text("error_description") == *e)
}

/// `_handle_error_response`, then `mark_refused_credential`: str(RefreshError(details,
/// response_data)) is the tuple of both.
fn refresh_error(body: &str, data: Option<&Value>, retryable: bool) -> ScanError {
    let message = match data {
        Some(Value::Object(map)) => {
            let details = match map.get("error") {
                Some(error) => format!(
                    "{}: {}",
                    google_http::py_str(error),
                    map.get("error_description").map(google_http::py_str).unwrap_or_else(|| "None".into())
                ),
                None => body.to_string(),
            };
            format!("({}, {})", deckard_core::py::repr(&details), py_dict(body))
        }
        // A body that is not an object is raised as it is: one argument, its str.
        _ => body.to_string(),
    };
    ScanError::Vendor { kind: "RefreshError", message, status: (!retryable).then_some(401), code: None }
}

fn py_dict(body: &str) -> String {
    PyJson::repr(body).unwrap_or_else(|| body.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keyless_source_needs_the_opt_in() {
        let err = service_account_credentials(&BTreeMap::new(), "Vertex AI source", "DECKARD_TEST_NEVER_SET").unwrap_err();
        assert_eq!(err.code(), "not_configured");
        assert!(err.message().starts_with("Vertex AI source has no 'service_account_key'."));
    }

    #[test]
    fn a_bad_key_is_reported_without_its_content() {
        let key = |v: &str| BTreeMap::from([(SERVICE_ACCOUNT_KEY_FIELD.to_string(), v.to_string())]);
        let err = service_account_credentials(&key("{\"type\": \"service_account\", \"secret\""), "S", "X").unwrap_err();
        assert_eq!(err.message(), "S's 'service_account_key' is not valid JSON (line 1, column 37). Paste the whole key file.");
        let err = service_account_credentials(&key("{\"type\": \"authorized_user\"}"), "S", "X").unwrap_err();
        assert!(err.message().contains("is not a service account key"));
        let err = service_account_credentials(&key("{\"type\": \"service_account\"}"), "S", "X").unwrap_err();
        assert_eq!(
            err.message(),
            "S's 'service_account_key' could not be loaded: Service account info was not in the expected format, missing \
             fields client_email, token_uri."
        );
    }

    #[test]
    fn a_refused_grant_reads_as_google_auth_raises_it() {
        let body = r#"{"error": "invalid_grant", "error_description": "Invalid JWT Signature."}"#;
        let data: Value = serde_json::from_str(body).unwrap();
        let err = refresh_error(body, Some(&data), false);
        assert_eq!(
            err.to_string(),
            "RefreshError: ('invalid_grant: Invalid JWT Signature.', {'error': 'invalid_grant', 'error_description': \
             'Invalid JWT Signature.'})"
        );
        assert_eq!(err.code(), "authentication_failed");
        assert!(can_retry(400, Some(&json!({"error": "temporarily_unavailable"}))));
    }
}
