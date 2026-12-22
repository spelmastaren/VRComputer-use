//! Client for the SwitchBot cloud API v1.1.

use base64::prelude::*;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const API: &str = "https://api.switch-bot.com";

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Credentials {
    pub token: String,
    pub secret: String,
}

// Keeps the token and secret out of logs and panics.
impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credentials(***)")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all(deserialize = "camelCase"))]
pub struct Device {
    pub device_id: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub device_type: String,
}

#[derive(Debug)]
pub enum Error {
    /// SwitchBot answered and did not carry out the command.
    Rejected(String),
    /// No usable answer. A command may or may not have been carried out.
    Uncertain(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Rejected(why) => write!(f, "SwitchBot nekade: {why}"),
            Error::Uncertain(why) => write!(f, "fick inget säkert svar från SwitchBot: {why}"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Deserialize)]
struct Reply {
    #[serde(rename = "statusCode")]
    status: i64,
    #[serde(default)]
    message: String,
    #[serde(default)]
    body: serde_json::Value,
}

pub struct Client {
    base: String,
    credentials: Credentials,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(credentials: Credentials) -> Self {
        Self::with_base(API, credentials)
    }

    /// Talks to another server, for tests.
    pub fn with_base(base: &str, credentials: Credentials) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            base: base.to_string(),
            credentials,
            agent,
        }
    }

    /// Presses the Bot once. Never retries: a second press could undo the first.
    pub fn press(&self, device_id: &str) -> Result<(), Error> {
        if device_id.is_empty() || !device_id.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(Error::Rejected("ogiltigt enhets-id".into()));
        }
        let (t, nonce, sign) = self.signature();
        let answer = self
            .agent
            .post(format!("{}/v1.1/devices/{device_id}/commands", self.base))
            .header("Authorization", &self.credentials.token)
            .header("t", &t)
            .header("nonce", &nonce)
            .header("sign", &sign)
            .send_json(serde_json::json!({
                "command": "press", "parameter": "default", "commandType": "command"
            }));
        read(answer).map(|_| ())
    }

    pub fn devices(&self) -> Result<Vec<Device>, Error> {
        let (t, nonce, sign) = self.signature();
        let answer = self
            .agent
            .get(format!("{}/v1.1/devices", self.base))
            .header("Authorization", &self.credentials.token)
            .header("t", &t)
            .header("nonce", &nonce)
            .header("sign", &sign)
            .call();
        let body = read(answer)?;
        serde_json::from_value(body.get("deviceList").cloned().unwrap_or_default())
            .map_err(|e| Error::Uncertain(e.to_string()))
    }

    fn signature(&self) -> (String, String, String) {
        let t = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .to_string();
        let nonce = uuid::Uuid::new_v4().to_string();
        let sign = sign(&self.credentials, &t, &nonce);
        (t, nonce, sign)
    }
}

/// Base64 of HMAC-SHA256 over token + time + nonce, as in SwitchBot's own examples.
pub fn sign(credentials: &Credentials, t: &str, nonce: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(credentials.secret.as_bytes())
        .expect("HMAC takes keys of any length");
    for part in [&credentials.token, t, nonce] {
        mac.update(part.as_bytes());
    }
    BASE64_STANDARD.encode(mac.finalize().into_bytes())
}

fn read(
    answer: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<serde_json::Value, Error> {
    let mut answer = answer.map_err(|e| Error::Uncertain(e.to_string()))?;
    match answer.status().as_u16() {
        200 => {}
        401 => {
            return Err(Error::Rejected(
                "fel token eller hemlighet, fel klocka på datorn, eller dagens gräns är nådd"
                    .into(),
            ))
        }
        429 => return Err(Error::Rejected("för många anrop, vänta en stund".into())),
        code if code < 500 => return Err(Error::Rejected(format!("HTTP {code}"))),
        code => return Err(Error::Uncertain(format!("HTTP {code}"))),
    }
    let reply: Reply = answer
        .body_mut()
        .read_json()
        .map_err(|e| Error::Uncertain(e.to_string()))?;
    match reply.status {
        100 => Ok(reply.body),
        152 => Err(Error::Rejected("enheten finns inte på kontot".into())),
        160 => Err(Error::Rejected(
            "enheten kan inte tryckas på, är det en Bot?".into(),
        )),
        161 => Err(Error::Rejected("Boten är offline".into())),
        171 => Err(Error::Rejected("SwitchBot-hubben är offline".into())),
        // The docs say "device states not synchronized", so the press may have happened.
        190 => Err(Error::Uncertain(format!("kod 190 {}", reply.message))),
        code => Err(Error::Rejected(format!("kod {code} {}", reply.message))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_matches_independent_value() {
        let c = Credentials {
            token: "token".into(),
            secret: "secret".into(),
        };
        assert_eq!(
            sign(&c, "1700000000000", "nonce"),
            "Ho/pm1Q6hyf9kroxzCu/cSBo7lGKad4tesq6eb2CpUg="
        );
    }

    #[test]
    fn debug_hides_secrets() {
        let c = Credentials {
            token: "abc".into(),
            secret: "def".into(),
        };
        let text = format!("{c:?}");
        assert!(!text.contains("abc") && !text.contains("def"));
    }
}
