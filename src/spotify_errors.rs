//! Readable explanations for Spotify sign-in failures. No UI here.
//!
//! Each function turns what Spotify sent back into: what failed, what Spotify
//! said (code and description, verbatim), and what usually causes it.

use serde_json::Value;

const SERVER_ERROR_CAUSES: &[&str] = &[
    "the app's owner needs Spotify Premium (required for apps in Development mode since February 2026)",
    "the Spotify account you approved with must be listed under User Management (at most 5 users per app)",
    "each developer may only have one Development-mode app (Client ID); check the dashboard for another app",
    "Spotify may be having problems: try again in a few minutes",
];

/// OAuth error codes Spotify sends to the callback (?error=...), and their usual causes.
fn authorize_info(code: &str) -> Option<(&'static str, &'static [&'static str])> {
    Some(match code {
        "access_denied" => (
            "You declined access on Spotify's page, or Spotify declined it for this account.",
            &[
                "If you didn't press Cancel: add your Spotify account to the app's User Management list in the Developer Dashboard",
            ],
        ),
        "server_error" => ("Spotify's sign-in service failed while handling the request.", SERVER_ERROR_CAUSES),
        "temporarily_unavailable" => (
            "Spotify's sign-in service is temporarily unavailable.",
            &["try again in a few minutes"],
        ),
        "invalid_scope" => (
            "Spotify did not accept the permissions KEXP asked for.",
            &["make sure the app has Web API ticked in the Developer Dashboard"],
        ),
        "invalid_request" => (
            "Spotify rejected the sign-in request.",
            &[
                "the Redirect URI in the dashboard must be exactly http://127.0.0.1/callback",
                "make sure the app has Web API ticked",
            ],
        ),
        "unauthorized_client" => (
            "This Spotify app is not allowed to sign in this way.",
            &["make sure the app has Web API ticked in the Developer Dashboard"],
        ),
        "unsupported_response_type" => (
            "Spotify rejected the sign-in request type.",
            &["make sure the app has Web API ticked in the Developer Dashboard"],
        ),
        _ => return None,
    })
}

/// Errors from the token endpoint (exchanging the code for tokens).
fn token_info(code: &str) -> Option<(&'static str, &'static [&'static str])> {
    Some(match code {
        "invalid_client" => (
            "Spotify did not accept the app's credentials.",
            &[
                "check the Client ID and Client Secret (copy them again from the app's Settings; the secret changes if it was rotated)",
            ],
        ),
        "invalid_grant" => (
            "Spotify did not accept the one-time sign-in code.",
            &[
                "the code is single-use and expires after a few minutes: choose Connect again and approve straight away",
                "the Redirect URI in the dashboard must be exactly http://127.0.0.1/callback",
            ],
        ),
        "unsupported_grant_type" => ("Spotify rejected the token request type.", &[]),
        "invalid_request" => ("Spotify rejected the token request.", &[]),
        _ => return None,
    })
}

fn normalise(code: &str) -> String {
    code.trim().to_lowercase().replace('-', "_")
}

fn compose(what: &str, said: &str, causes: &[&str]) -> String {
    let mut lines = vec![what.to_string()];
    if !said.is_empty() {
        lines.push(format!("Spotify said: {said}"));
    }
    if !causes.is_empty() {
        lines.push("Things to check:".into());
        lines.extend(causes.iter().map(|c| format!("• {c}")));
    }
    lines.join("\n")
}

fn said(code: &str, description: &str, status: Option<u16>) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in [code, description] {
        if !part.is_empty() && !parts.contains(&part) {
            parts.push(part);
        }
    }
    let text = parts.join(" — ");
    match status {
        Some(status) if status != 0 => {
            if text.is_empty() { format!("HTTP {status}") } else { format!("HTTP {status}, {text}") }
        }
        _ => text,
    }
}

fn text(data: Option<&Value>, key: &str) -> String {
    match data.and_then(|d| d.get(key)) {
        Some(Value::String(s)) => s.clone(),
        None | Some(Value::Null) => String::new(),
        Some(other) => other.to_string(),
    }
}

/// The callback carried ?error=... instead of a code.
pub fn authorize_error(params: &std::collections::HashMap<String, String>) -> String {
    let code = params.get("error").filter(|c| !c.is_empty()).map_or("unknown", String::as_str);
    let description = params.get("error_description").map_or("", String::as_str);
    let (what, causes) =
        authorize_info(&normalise(code)).unwrap_or(("Spotify did not complete the sign-in.", SERVER_ERROR_CAUSES));
    compose(&format!("Spotify sign-in failed. {what}"), &said(code, description, None), causes)
}

/// The code-for-token exchange failed.
pub fn token_error(status: u16, data: Option<&Value>, network_error: &str) -> String {
    if status == 0 {
        return compose(
            "Could not reach Spotify to finish the sign-in.",
            network_error,
            &["check the internet connection, then choose Connect again"],
        );
    }
    let data = data.filter(|d| d.is_object());
    let code = text(data, "error");
    let description = text(data, "error_description");
    let (what, mut causes) = token_info(&normalise(&code)).unwrap_or(("Spotify refused the sign-in.", &[]));
    if status >= 500 && causes.is_empty() {
        causes = &["Spotify may be having problems: try again in a few minutes"];
    }
    compose(&format!("Spotify sign-in failed. {what}"), &said(&code, &description, Some(status)), causes)
}

/// Signed in, but reading the profile (GET /me) failed.
pub fn profile_error(status: u16, data: Option<&Value>, network_error: &str) -> String {
    if status == 0 {
        return compose("Could not reach Spotify to read your profile.", network_error, &[]);
    }
    let message = api_message(data);
    let causes: &[&str] = match status {
        403 => &[
            "add your Spotify account to the app's User Management list in the Developer Dashboard",
            "the app's owner needs Spotify Premium",
            "Spotify has had intermittent 403s for Development-mode apps: try again later",
        ],
        429 => &["Spotify is limiting requests for this app: wait a while and try again"],
        s if s >= 500 => &["Spotify may be having problems: try again in a few minutes"],
        _ => &[],
    };
    compose("Signed in, but could not read your Spotify profile.", &said(&message, "", Some(status)), causes)
}

/// Spotify's own words from a Web API error body ({"error": {...}}).
pub fn api_message(data: Option<&Value>) -> String {
    match data.and_then(|d| d.get("error")) {
        Some(Value::Object(error)) => match error.get("message") {
            Some(Value::String(m)) => m.clone(),
            None | Some(Value::Null) => String::new(),
            Some(other) => other.to_string(),
        },
        Some(Value::String(s)) => s.clone(),
        None | Some(Value::Null) => String::new(),
        Some(other) => other.to_string(),
    }
}

pub fn is_scope_error(status: u16, data: Option<&Value>) -> bool {
    status == 403 && api_message(data).to_lowercase().contains("scope")
}

/// One line for a failed Web API call, e.g. in a save notification.
pub fn api_error(status: u16, data: Option<&Value>, network_error: &str) -> String {
    if status == 0 {
        let reason = if network_error.is_empty() { "network error" } else { network_error };
        return format!("no reply from Spotify ({reason})");
    }
    let mut text = format!("HTTP {status}");
    let message = api_message(data);
    if !message.is_empty() {
        text += &format!(": {message}");
    }
    if is_scope_error(status, data) {
        text += ". Reconnect Spotify from the KEXP menu to grant the missing permission";
    } else if status == 403 {
        text += ". Is your account listed under User Management in the Developer Dashboard?";
    } else if status == 429 {
        text += ". Spotify is limiting requests; try again later";
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn server_error_explains_likely_causes() {
        for code in ["server_error", "server-error", "SERVER_ERROR"] {
            let message = authorize_error(&params(&[("error", code)]));
            assert!(message.contains(&format!("Spotify said: {code}")));
            assert!(message.contains("Premium") && message.contains("User Management"));
            assert!(message.contains("one Development-mode app"));
        }
    }

    #[test]
    fn authorize_error_includes_spotify_description() {
        let message = authorize_error(&params(&[("error", "access_denied"), ("error_description", "user said no")]));
        assert!(message.contains("Spotify said: access_denied — user said no"));
        assert!(message.contains("declined"));
    }

    #[test]
    fn unknown_authorize_error_still_explained() {
        let message = authorize_error(&params(&[("error", "something_new")]));
        assert!(message.contains("something_new") && message.contains("Things to check"));
    }

    #[test]
    fn token_errors() {
        let body = json!({"error": "invalid_client", "error_description": "Invalid client secret"});
        let message = token_error(400, Some(&body), "");
        assert!(message.contains("HTTP 400, invalid_client — Invalid client secret"));
        assert!(message.contains("Client Secret"));
        assert!(token_error(400, Some(&json!({"error": "invalid_grant"})), "").contains("single-use"));
        assert!(token_error(503, None, "").contains("try again"));
        let message = token_error(0, None, "Host accounts.spotify.com not found");
        assert!(message.contains("Could not reach Spotify") && message.contains("not found"));
    }

    #[test]
    fn profile_errors() {
        let message = profile_error(403, Some(&json!({"error": {"status": 403, "message": "Forbidden"}})), "");
        assert!(message.contains("HTTP 403, Forbidden") && message.contains("User Management"));
        assert!(profile_error(429, None, "").contains("limiting"));
    }

    #[test]
    fn api_errors() {
        let scope = json!({"error": {"status": 403, "message": "Insufficient client scope"}});
        assert!(is_scope_error(403, Some(&scope)) && !is_scope_error(403, Some(&json!({"error": "Forbidden"}))));
        assert!(api_error(403, Some(&scope), "").starts_with("HTTP 403: Insufficient client scope. Reconnect"));
        assert!(api_error(403, Some(&json!({"error": {"message": "Forbidden"}})), "").contains("User Management"));
        assert!(api_error(429, None, "").contains("limiting"));
        assert_eq!(api_error(0, None, "Connection refused"), "no reply from Spotify (Connection refused)");
    }
}
