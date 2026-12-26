use std::time::Duration;
use ureq::{
    Agent,
    config::Config,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

pub fn agent(secs: u64, redirects: u32) -> Agent {
    Config::builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .https_only(true)
        .max_redirects(redirects)
        .timeout_global(Some(Duration::from_secs(secs)))
        .timeout_connect(Some(Duration::from_secs(6)))
        .user_agent("PearLite/0.1 (Windows)")
        .build()
        .new_agent()
}

pub fn encoded(s: &str) -> String {
    let mut result = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            result.push(b as char)
        } else {
            result.push_str(&format!("%{b:02X}"))
        }
    }
    result
}
