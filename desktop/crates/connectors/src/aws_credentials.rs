//! An AWS source's credentials. Port of `discovery/aws_credentials.py`, without
//! `role_arn`: assuming a role is out of the spike's scope and is refused by name.

use std::collections::BTreeMap;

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
    if !role_arn.is_empty() {
        return Err(ScanError::Configuration(format!(
            "{source} sets '{ROLE_ARN_FIELD}', which this spike does not assume yet."
        )));
    }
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

/// `describe_credentials`.
pub fn describe(credentials: &BTreeMap<String, String>) -> &'static str {
    if field(credentials, ACCESS_KEY_ID_FIELD).is_empty() {
        "this engine's own credentials"
    } else {
        "the source's access key"
    }
}
