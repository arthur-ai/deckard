//! An AWS source's credentials. Port of `discovery/aws_credentials.py`.
//!
//! `sdk_config` still refuses `role_arn` for the connectors that call it. A connector
//! that assumes roles (EC2, across an organization's accounts) builds its `base_config`
//! and a `RoleSession` on top: the role is assumed at the first call that needs it, as
//! botocore's `AssumeRoleCredentialFetcher` does, so a refusal surfaces from that call.

use std::{collections::BTreeMap, sync::Arc};

use aws_config::{
    BehaviorVersion, Region, SdkConfig, retry::RetryConfig, timeout::TimeoutConfig,
};
use aws_credential_types::Credentials;

use deckard_core::scan::ScanError;

pub const ACCESS_KEY_ID_FIELD: &str = "access_key_id";
pub const SECRET_ACCESS_KEY_FIELD: &str = "secret_access_key";
pub const ROLE_ARN_FIELD: &str = "role_arn";
pub const EXTERNAL_ID_FIELD: &str = "external_id";
pub const SENSITIVE_FIELDS: &[&str] = &[ACCESS_KEY_ID_FIELD, SECRET_ACCESS_KEY_FIELD];

/// `REGION_NAME`.
pub const REGION_NAME: &str = r"^[a-z]{2}(-[a-z]+)+-\d{1,2}$";

fn field<'a>(map: &'a BTreeMap<String, String>, key: &str) -> &'a str {
    map.get(key).map(|v| v.trim()).unwrap_or("")
}

/// `aws_session`: the source's SDK config, or the configuration error naming what is
/// missing. Clients built from it retry in the SDK's standard mode, 8 attempts, as
/// botocore's standard mode with `max_attempts=8`; a caller that paces its own calls
/// overrides that per client.
pub async fn sdk_config(
    credentials: &BTreeMap<String, String>,
    source_fields: &BTreeMap<String, String>,
    source: &str,
    allow_default_env_var: &str,
    region: Option<&str>,
) -> Result<SdkConfig, ScanError> {
    if !field(source_fields, ROLE_ARN_FIELD).is_empty() {
        base_checks(credentials, source_fields, source, allow_default_env_var)?;
        return Err(ScanError::Configuration(format!(
            "{source} sets '{ROLE_ARN_FIELD}', which this spike does not assume yet."
        )));
    }
    base_config(credentials, source_fields, source, allow_default_env_var, region).await
}

/// `aws_session`'s checks, in its order.
fn base_checks(
    credentials: &BTreeMap<String, String>,
    source_fields: &BTreeMap<String, String>,
    source: &str,
    allow_default_env_var: &str,
) -> Result<(), ScanError> {
    let key_id = field(credentials, ACCESS_KEY_ID_FIELD);
    let secret = field(credentials, SECRET_ACCESS_KEY_FIELD);
    let role_arn = field(source_fields, ROLE_ARN_FIELD);
    let external_id = field(source_fields, EXTERNAL_ID_FIELD);
    if key_id.is_empty() != secret.is_empty() {
        let missing = if key_id.is_empty() { ACCESS_KEY_ID_FIELD } else { SECRET_ACCESS_KEY_FIELD };
        return Err(ScanError::Configuration(format!(
            "{source} has half an access key: '{missing}' is empty. Set both \
             '{ACCESS_KEY_ID_FIELD}' and '{SECRET_ACCESS_KEY_FIELD}', or neither."
        )));
    }
    if !external_id.is_empty() && role_arn.is_empty() {
        return Err(ScanError::Configuration(format!(
            "{source} sets '{EXTERNAL_ID_FIELD}' without '{ROLE_ARN_FIELD}'. An external ID \
             is only sent when assuming a role."
        )));
    }
    // `default_credentials_allowed`, or the desktop app's opt-in: the AWS SDK's default
    // chain then finds the user's own login (environment, profile, SSO, ...).
    let opted_in = deckard_core::ambient::allowed(allow_default_env_var);
    if key_id.is_empty() && !opted_in {
        return Err(ScanError::Configuration(format!(
            "{source} has no '{ACCESS_KEY_ID_FIELD}' and '{SECRET_ACCESS_KEY_FIELD}'. Set them, \
             with '{ROLE_ARN_FIELD}' if the key should assume a role, or set \
             {allow_default_env_var}=true on this engine to use its own AWS credentials."
        )));
    }
    Ok(())
}

/// `aws_session` before any role: the source's key, or the default chain where the
/// engine opted in. `role_arn` is the caller's to assume (`RoleSession`).
pub async fn base_config(
    credentials: &BTreeMap<String, String>,
    source_fields: &BTreeMap<String, String>,
    source: &str,
    allow_default_env_var: &str,
    region: Option<&str>,
) -> Result<SdkConfig, ScanError> {
    base_checks(credentials, source_fields, source, allow_default_env_var)?;
    let key_id = field(credentials, ACCESS_KEY_ID_FIELD);
    let secret = field(credentials, SECRET_ACCESS_KEY_FIELD);
    let mut loader = aws_config::defaults(BehaviorVersion::latest())
        .retry_config(RetryConfig::standard().with_max_attempts(8))
        .timeout_config(
            TimeoutConfig::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .read_timeout(std::time::Duration::from_secs(30))
                .build(),
        );
    if let Some(region) = region {
        loader = loader.region(Region::new(region.to_string()));
    }
    if !key_id.is_empty() {
        loader = loader.credentials_provider(Credentials::new(key_id, secret, None, None, "source"));
    }
    Ok(loader.load().await)
}

/// `describe_credentials` with the source's role, if it names one.
pub fn describe_with_role(credentials: &BTreeMap<String, String>, source_fields: &BTreeMap<String, String>) -> String {
    let role = field(source_fields, ROLE_ARN_FIELD);
    if role.is_empty() {
        return describe(credentials).to_string();
    }
    let with = if field(credentials, ACCESS_KEY_ID_FIELD).is_empty() {
        "this engine's own credentials"
    } else {
        "the source's access key"
    };
    format!("role {role}, assumed with {with}")
}

/// A role to assume: `assumed_role_session`'s arguments.
#[derive(Debug, Clone)]
pub struct Role {
    pub arn: String,
    pub external_id: Option<String>,
    pub session_name: String,
}

/// Why a role could not be assumed: STS's error code and message, or the transport's.
#[derive(Debug, Clone)]
pub enum AssumeRoleError {
    Service { code: String, message: String },
    Unreachable(String),
}

/// A session whose credentials are a role's, assumed with its parent's the first time
/// they are asked for and again when they near expiry (botocore's advisory refresh, 15
/// minutes ahead). STS is called in the parent's region. Clones share the assumption.
#[derive(Clone)]
pub struct RoleSession {
    inner: Arc<RoleSessionInner>,
}

struct RoleSessionInner {
    parent: Parent,
    role: Option<Role>,
    resolved: tokio::sync::Mutex<Option<(SdkConfig, Option<std::time::SystemTime>)>>,
}

enum Parent {
    Config(SdkConfig),
    Session(RoleSession),
}

type Resolved<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = Result<SdkConfig, AssumeRoleError>> + Send + 'a>>;

impl RoleSession {
    /// The base config itself, or `role` assumed with it.
    pub fn new(base: SdkConfig, role: Option<Role>) -> Self {
        Self { inner: Arc::new(RoleSessionInner { parent: Parent::Config(base), role, resolved: Default::default() }) }
    }

    /// `role` assumed with this session's credentials.
    pub fn assume(&self, role: Role) -> Self {
        Self {
            inner: Arc::new(RoleSessionInner {
                parent: Parent::Session(self.clone()),
                role: Some(role),
                resolved: Default::default(),
            }),
        }
    }

    /// The region the session was made for.
    pub fn region(&self) -> Option<String> {
        match &self.inner.parent {
            Parent::Config(c) => c.region().map(|r| r.to_string()),
            Parent::Session(s) => s.region(),
        }
    }

    /// The config to build clients from, assuming the role if it is due.
    pub fn config(&self) -> Resolved<'_> {
        Box::pin(async move {
            let parent = match &self.inner.parent {
                Parent::Config(c) => c.clone(),
                Parent::Session(s) => s.config().await?,
            };
            let Some(role) = &self.inner.role else { return Ok(parent) };
            let mut resolved = self.inner.resolved.lock().await;
            let fresh = |expiry: &Option<std::time::SystemTime>| {
                expiry.is_none_or(|e| {
                    e.duration_since(std::time::SystemTime::now()).is_ok_and(|left| left.as_secs() > 15 * 60)
                })
            };
            if let Some((config, expiry)) = resolved.as_ref()
                && fresh(expiry)
            {
                return Ok(config.clone());
            }
            let sts = aws_sdk_sts::Client::new(&parent);
            let mut request = sts.assume_role().role_arn(&role.arn).role_session_name(&role.session_name);
            if let Some(external_id) = &role.external_id {
                request = request.external_id(external_id);
            }
            let answer = request.send().await.map_err(|e| {
                use aws_smithy_types::error::metadata::ProvideErrorMetadata;
                match &e {
                    aws_smithy_runtime_api::client::result::SdkError::ServiceError(context) => AssumeRoleError::Service {
                        code: context.err().code().unwrap_or_default().to_string(),
                        message: context.err().message().unwrap_or_default().to_string(),
                    },
                    _ => AssumeRoleError::Unreachable(aws_smithy_types::error::display::DisplayErrorContext(&e).to_string()),
                }
            })?;
            let Some(c) = answer.credentials() else {
                return Err(AssumeRoleError::Unreachable("AssumeRole answered with no credentials".into()));
            };
            let expiry = std::time::SystemTime::try_from(*c.expiration()).ok();
            let credentials =
                Credentials::new(c.access_key_id(), c.secret_access_key(), Some(c.session_token().to_string()), expiry, "assume-role");
            let config = parent
                .to_builder()
                .credentials_provider(aws_credential_types::provider::SharedCredentialsProvider::new(credentials))
                .build();
            *resolved = Some((config.clone(), expiry));
            Ok(config)
        })
    }
}

/// `describe_credentials`.
pub fn describe(credentials: &BTreeMap<String, String>) -> &'static str {
    if field(credentials, ACCESS_KEY_ID_FIELD).is_empty() {
        "this engine's own credentials"
    } else {
        "the source's access key"
    }
}
