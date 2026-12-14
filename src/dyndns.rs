//! Keeps a DNS name pointing at this computer's current address, so the
//! phone reaches it by one fixed URL on any network (home Wi-Fi, the
//! phone's own hotspot, where `.local` names do not resolve). Private
//! addresses are fine: the name only has to resolve for devices on the
//! same network.
//!
//! Providers: the OVH API (a key restricted to the one record), the dyndns2
//! protocol (OVH DynHost, No-IP, Dynu and most others), DuckDNS.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::net::IpAddr;
use std::time::Duration;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    /// OVH API: application key and secret, consumer key, record id.
    #[default]
    Ovh,
    /// dyndns2 protocol: update URL, user name and password.
    Dyndns2,
    /// DuckDNS: token.
    Duckdns,
}

impl Provider {
    pub const ALL: [Provider; 3] = [Provider::Ovh, Provider::Dyndns2, Provider::Duckdns];

    pub fn label(self) -> &'static str {
        match self {
            Provider::Ovh => "OVH API",
            Provider::Dyndns2 => "dyndns2 (OVH DynHost, No-IP, Dynu…)",
            Provider::Duckdns => "DuckDNS",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DynDnsConfig {
    pub enabled: bool,
    pub provider: Provider,
    /// The name to keep up to date, e.g. pingtray.example.com (DuckDNS:
    /// name.duckdns.org).
    pub hostname: String,
    /// OVH: API endpoint (eu, ca, us).
    pub ovh_endpoint: String,
    pub ovh_application_key: String,
    pub ovh_application_secret: String,
    pub ovh_consumer_key: String,
    /// OVH: the A record's id (a key restricted to that record cannot
    /// look it up).
    pub ovh_record_id: Option<u64>,
    /// OVH: the zone, if not the last two labels of the hostname.
    pub ovh_zone: Option<String>,
    /// dyndns2: e.g. https://www.ovh.com/nic/update
    pub update_url: String,
    pub username: String,
    pub password: String,
    /// DuckDNS token.
    pub token: String,
}

impl DynDnsConfig {
    /// Hostname to use in URLs, when the name is kept up to date.
    pub fn active_hostname(&self) -> Option<&str> {
        let h = self.hostname.trim();
        (self.enabled && !h.is_empty()).then_some(h)
    }

    fn zone(&self) -> String {
        self.ovh_zone.clone().filter(|z| !z.is_empty()).unwrap_or_else(|| {
            let labels: Vec<&str> = self.hostname.trim().trim_end_matches('.').split('.').collect();
            labels[labels.len().saturating_sub(2)..].join(".")
        })
    }
}

/// The address other devices on the network see (the route to the
/// internet; no packet is sent).
pub fn current_ip() -> Option<IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    s.local_addr().ok().map(|a| a.ip()).filter(|ip| !ip.is_unspecified())
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .http_status_as_error(false)
        .user_agent(concat!("pingtray/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// Points the name at `ip`.
pub fn update(cfg: &DynDnsConfig, ip: IpAddr) -> Result<()> {
    match cfg.provider {
        Provider::Ovh => ovh_update(cfg, ip),
        Provider::Dyndns2 => dyndns2_update(cfg, ip),
        Provider::Duckdns => duckdns_update(cfg, ip),
    }
}

// ---- OVH API ----

fn ovh_base(cfg: &DynDnsConfig) -> String {
    let host = match cfg.ovh_endpoint.trim() {
        "ca" | "ovh-ca" => "ca.api.ovh.com",
        "us" | "ovh-us" => "api.us.ovhcloud.com",
        _ => "eu.api.ovh.com",
    };
    format!("https://{host}/1.0")
}

/// `$1$` + SHA-1 of secret+consumer+method+url+body+timestamp.
fn ovh_signature(secret: &str, consumer: &str, method: &str, url: &str, body: &str, ts: i64) -> String {
    let digest = Sha1::digest(format!("{secret}+{consumer}+{method}+{url}+{body}+{ts}").as_bytes());
    format!("$1${}", digest.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

fn ovh_call(cfg: &DynDnsConfig, method: &str, path: &str, body: &str) -> Result<String> {
    let agent = agent();
    let base = ovh_base(cfg);
    let ts: i64 = agent.get(format!("{base}/auth/time")).call()?.body_mut().read_to_string()?.trim().parse()?;
    let url = format!("{base}{path}");
    let sig = ovh_signature(cfg.ovh_application_secret.trim(), cfg.ovh_consumer_key.trim(), method, &url, body, ts);
    let headers = [
        ("X-Ovh-Application", cfg.ovh_application_key.trim().to_string()),
        ("X-Ovh-Consumer", cfg.ovh_consumer_key.trim().to_string()),
        ("X-Ovh-Timestamp", ts.to_string()),
        ("X-Ovh-Signature", sig),
        ("Content-Type", "application/json".to_string()),
    ];
    let mut resp = match method {
        "GET" => headers.iter().fold(agent.get(&url), |r, (k, v)| r.header(*k, v)).call()?,
        "PUT" => headers.iter().fold(agent.put(&url), |r, (k, v)| r.header(*k, v)).send(body)?,
        _ => headers.iter().fold(agent.post(&url), |r, (k, v)| r.header(*k, v)).send(body)?,
    };
    let status = resp.status();
    let text = resp.body_mut().read_to_string().unwrap_or_default();
    if !status.is_success() {
        let msg = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v["message"].as_str().map(str::to_string))
            .unwrap_or(text);
        bail!("OVH {method} {path}: {status}: {msg}");
    }
    Ok(text)
}

fn ovh_update(cfg: &DynDnsConfig, ip: IpAddr) -> Result<()> {
    let zone = cfg.zone();
    let id = cfg.ovh_record_id.context("OVH: the record id is missing")?;
    let path = format!("/domain/zone/{zone}/record/{id}");
    let record: serde_json::Value = serde_json::from_str(&ovh_call(cfg, "GET", &path, "")?)?;
    let want_type = if ip.is_ipv4() { "A" } else { "AAAA" };
    if record["fieldType"].as_str() != Some(want_type) {
        bail!("OVH: record {id} is not of type {want_type}");
    }
    if record["target"].as_str() == Some(&ip.to_string()) {
        return Ok(());
    }
    let body = serde_json::json!({ "target": ip.to_string(), "ttl": 60 }).to_string();
    ovh_call(cfg, "PUT", &path, &body)?;
    ovh_call(cfg, "POST", &format!("/domain/zone/{zone}/refresh"), "")?;
    Ok(())
}

// ---- dyndns2 and DuckDNS ----

fn dyndns2_update(cfg: &DynDnsConfig, ip: IpAddr) -> Result<()> {
    use base64::Engine;
    let base = cfg.update_url.trim();
    if base.is_empty() {
        bail!("dyndns2: the update URL is missing");
    }
    let sep = if base.contains('?') { '&' } else { '?' };
    let url = format!("{base}{sep}system=dyndns&hostname={}&myip={ip}", cfg.hostname.trim());
    let auth = base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", cfg.username.trim(), cfg.password));
    let mut resp = agent().get(&url).header("Authorization", format!("Basic {auth}")).call()?;
    let text = resp.body_mut().read_to_string().unwrap_or_default();
    let answer = text.split_whitespace().next().unwrap_or("");
    if resp.status().is_success() && (answer == "good" || answer == "nochg") {
        return Ok(());
    }
    bail!("dyndns2: {} {}", resp.status(), text.trim());
}

fn duckdns_update(cfg: &DynDnsConfig, ip: IpAddr) -> Result<()> {
    let name = cfg.hostname.trim().trim_end_matches(".duckdns.org");
    let url = format!("https://www.duckdns.org/update?domains={name}&token={}&ip={ip}", cfg.token.trim());
    let text = agent().get(&url).call()?.body_mut().read_to_string()?;
    if text.trim() == "OK" {
        return Ok(());
    }
    bail!("DuckDNS refused the update ({})", text.trim());
}

// ---- background loop ----

fn status_path() -> std::path::PathBuf {
    crate::config::data_dir().join("dyndns_status")
}

/// The last outcome, for the settings window (another process).
pub fn last_status() -> Option<String> {
    std::fs::read_to_string(status_path()).ok().map(|s| s.trim().to_string())
}

fn set_status(text: &str) {
    let line = format!("{} {text}", chrono::Local::now().format("%H:%M"));
    let _ = std::fs::write(status_path(), line);
}

/// Checks the address every 15 s and updates the name when it changed
/// (retrying a failed update every minute).
pub fn spawn(cfg: DynDnsConfig) {
    let Some(host) = cfg.active_hostname().map(str::to_string) else { return };
    std::thread::spawn(move || {
        let mut published: Option<IpAddr> = None;
        let mut failed_at: Option<std::time::Instant> = None;
        loop {
            if let Some(ip) = current_ip()
                && published != Some(ip)
                && failed_at.is_none_or(|t| t.elapsed() > Duration::from_secs(60))
            {
                match update(&cfg, ip) {
                    Ok(()) => {
                        tracing::info!("dyndns: {host} -> {ip}");
                        set_status(&format!("{host} → {ip}"));
                        published = Some(ip);
                        failed_at = None;
                    }
                    Err(e) => {
                        tracing::warn!("dyndns: {e:#}");
                        set_status(&format!("update failed: {e:#}"));
                        failed_at = Some(std::time::Instant::now());
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(15));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_and_signature() {
        let cfg = DynDnsConfig { hostname: "pingtray.example.com".into(), ..Default::default() };
        assert_eq!(cfg.zone(), "example.com");
        let s = ovh_signature("s", "c", "GET", "https://eu.api.ovh.com/1.0/x", "", 1);
        assert_eq!(s.len(), 3 + 40);
        assert!(s.starts_with("$1$"));
        // sha1("s+c+GET+https://eu.api.ovh.com/1.0/x++1")
        let want = Sha1::digest(b"s+c+GET+https://eu.api.ovh.com/1.0/x++1");
        assert_eq!(&s[3..], want.iter().map(|b| format!("{b:02x}")).collect::<String>());
    }
}
