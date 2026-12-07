//! Small async HTTP client for api.kexp.org and artwork downloads.

use std::time::Duration;

use serde_json::Value;

use crate::{VERSION, rt};

pub const API: &str = "https://api.kexp.org";

/// Hidden test hook: `KEXP_API=http://127.0.0.1:PORT` points the app at a
/// stand-in server for the API and the live streams (`/stream/<quality>`),
/// as scripts/make_screenshots.py does.
pub fn test_server() -> Option<&'static str> {
    static SERVER: std::sync::LazyLock<Option<String>> =
        std::sync::LazyLock::new(|| std::env::var("KEXP_API").ok().filter(|s| !s.is_empty()));
    SERVER.as_deref()
}

/// `API + path`, with the parameters that have a value as the query.
pub fn api_url(path: &str, params: &[(&str, Option<String>)]) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in params {
        if let Some(value) = value {
            query.append_pair(key, value);
        }
    }
    let query = query.finish();
    let api = test_server().unwrap_or(API);
    if query.is_empty() { format!("{api}{path}") } else { format!("{api}{path}?{query}") }
}

#[derive(Clone)]
pub struct Api {
    client: reqwest::Client,
}

impl Default for Api {
    fn default() -> Self {
        Self::new()
    }
}

impl Api {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent(format!("kexp-tray/{VERSION}"))
            .timeout(Duration::from_secs(15))
            .build()
            .expect("HTTP client");
        Api { client }
    }

    /// The body of `url`, or None on any network or HTTP error.
    pub async fn get(&self, url: String) -> Option<Vec<u8>> {
        let client = self.client.clone();
        rt::run(async move {
            let result = async {
                let response = client.get(&url).send().await?.error_for_status()?;
                response.bytes().await
            }
            .await;
            match result {
                Ok(body) => Some(body.to_vec()),
                Err(err) => {
                    log::warn!("GET {url} failed: {err}");
                    None
                }
            }
        })
        .await
    }

    pub async fn get_json(&self, url: String) -> Option<Value> {
        let body = self.get(url.clone()).await?;
        match serde_json::from_slice(&body) {
            Ok(value) => Some(value),
            Err(err) => {
                log::warn!("bad JSON from {url}: {err}");
                None
            }
        }
    }
}
