//! The connectors this build has, by vendor: `discovery.standalone_connectors()`.

pub mod aws_bedrock;
pub mod aws_credentials;

use crate::{
    config::Scan,
    scan::{Publisher, ScanError},
};

/// The keys a vendor's connector reads as credentials, or None for no connector.
pub fn sensitive_fields(vendor: &str) -> Option<&'static [&'static str]> {
    match vendor {
        aws_bedrock::VENDOR => Some(aws_credentials::SENSITIVE_FIELDS),
        _ => None,
    }
}

pub async fn scan(scan: &Scan, publisher: &mut Publisher<'_>) -> Result<(), ScanError> {
    match scan.vendor.as_str() {
        aws_bedrock::VENDOR => aws_bedrock::scan(scan, publisher).await,
        other => Err(ScanError::Configuration(format!(
            "No discovery connector is registered for vendor '{other}'"
        ))),
    }
}
