//! Whether a source with no credentials may run as this process's own identity.
//!
//! The engine opts in per vendor with an environment variable
//! (`ARTHUR_ENGINE_AWS_BEDROCK_ALLOW_DEFAULT_CREDENTIALS`, `ARTHUR_ENGINE_GCP_VERTEX_ALLOW_ADC`,
//! ...): without it a keyless source fails, naming its credential fields. On a server
//! that identity is the pod's; in the desktop app it is the person's own cloud login
//! (an AWS profile or SSO session, `gcloud auth application-default login`), and the
//! person running the app is the operator who opts in. So the app calls
//! `allow_own_identity(true)` once at startup; the variables still work as they do in
//! the engine.

use std::sync::atomic::{AtomicBool, Ordering};

static ALLOWED: AtomicBool = AtomicBool::new(false);

/// Opt every vendor in (or back out) for this process.
pub fn allow_own_identity(allowed: bool) {
    ALLOWED.store(allowed, Ordering::SeqCst);
}

/// `default_credentials_allowed` / `adc_allowed`: the process opted in, or `env_var` is
/// set to 1, true or yes.
pub fn allowed(env_var: &str) -> bool {
    ALLOWED.load(Ordering::SeqCst)
        || matches!(std::env::var(env_var).unwrap_or_default().trim().to_lowercase().as_str(), "1" | "true" | "yes")
}

/// Whether this process opted in with `allow_own_identity`.
pub fn own_identity_allowed() -> bool {
    ALLOWED.load(Ordering::SeqCst)
}
