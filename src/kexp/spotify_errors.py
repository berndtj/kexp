"""Readable explanations for Spotify sign-in failures. No Qt here.

Each function turns what Spotify sent back into: what failed, what Spotify
said (code and description, verbatim), and what usually causes it.
"""

# OAuth error codes Spotify sends to the callback (?error=...), and their usual causes.
_AUTHORIZE = {
    "access_denied": (
        "You declined access on Spotify's page, or Spotify declined it for this account.",
        [
            (
                "If you didn't press Cancel: add your Spotify account to the app's "
                "User Management list in the Developer Dashboard"
            ),
        ],
    ),
    "server_error": (
        "Spotify's sign-in service failed while handling the request.",
        [
            (
                "the app's owner needs Spotify Premium (required for apps in Development "
                "mode since February 2026)"
            ),
            (
                "the Spotify account you approved with must be listed under User Management "
                "(at most 5 users per app)"
            ),
            (
                "each developer may only have one Development-mode app (Client ID); check "
                "the dashboard for another app"
            ),
            "Spotify may be having problems: try again in a few minutes",
        ],
    ),
    "temporarily_unavailable": (
        "Spotify's sign-in service is temporarily unavailable.",
        ["try again in a few minutes"],
    ),
    "invalid_scope": (
        "Spotify did not accept the permissions KEXP asked for.",
        ["make sure the app has Web API ticked in the Developer Dashboard"],
    ),
    "invalid_request": (
        "Spotify rejected the sign-in request.",
        [
            "the Redirect URI in the dashboard must be exactly http://127.0.0.1/callback",
            "make sure the app has Web API ticked",
        ],
    ),
    "unauthorized_client": (
        "This Spotify app is not allowed to sign in this way.",
        ["make sure the app has Web API ticked in the Developer Dashboard"],
    ),
    "unsupported_response_type": (
        "Spotify rejected the sign-in request type.",
        ["make sure the app has Web API ticked in the Developer Dashboard"],
    ),
}

# Errors from the token endpoint (exchanging the code for tokens).
_TOKEN = {
    "invalid_client": (
        "Spotify did not accept the app's credentials.",
        [
            (
                "check the Client ID and Client Secret (copy them again from the app's "
                "Settings; the secret changes if it was rotated)"
            ),
        ],
    ),
    "invalid_grant": (
        "Spotify did not accept the one-time sign-in code.",
        [
            (
                "the code is single-use and expires after a few minutes: choose Connect "
                "again and approve straight away"
            ),
            "the Redirect URI in the dashboard must be exactly http://127.0.0.1/callback",
        ],
    ),
    "unsupported_grant_type": ("Spotify rejected the token request type.", []),
    "invalid_request": ("Spotify rejected the token request.", []),
}


def _normalise(code: str) -> str:
    return code.strip().lower().replace("-", "_")


def _compose(what: str, said: str, causes: list[str]) -> str:
    lines = [what]
    if said:
        lines.append(f"Spotify said: {said}")
    if causes:
        lines.append("Things to check:")
        lines += [f"• {cause}" for cause in causes]
    return "\n".join(lines)


def _said(code: str, description: str = "", status: int | None = None) -> str:
    parts = [p for p in (code, description) if p]
    said = " — ".join(dict.fromkeys(parts))  # drop a description equal to the code
    if status:
        said = f"HTTP {status}" + (f", {said}" if said else "")
    return said


def authorize_error(params: dict[str, str]) -> str:
    """The callback carried ?error=... instead of a code."""
    code = params.get("error", "") or "unknown"
    description = params.get("error_description", "")
    what, causes = _AUTHORIZE.get(
        _normalise(code),
        ("Spotify did not complete the sign-in.", list(_AUTHORIZE["server_error"][1])),
    )
    return _compose(f"Spotify sign-in failed. {what}", _said(code, description), causes)


def token_error(status: int, data, network_error: str = "") -> str:
    """The code-for-token exchange failed."""
    if status == 0:
        return _compose(
            "Could not reach Spotify to finish the sign-in.",
            network_error,
            ["check the internet connection, then choose Connect again"],
        )
    data = data if isinstance(data, dict) else {}
    code = str(data.get("error") or "")
    description = str(data.get("error_description") or "")
    what, causes = _TOKEN.get(_normalise(code), ("Spotify refused the sign-in.", []))
    if status >= 500 and not causes:
        causes = ["Spotify may be having problems: try again in a few minutes"]
    return _compose(f"Spotify sign-in failed. {what}", _said(code, description, status), causes)


def profile_error(status: int, data, network_error: str = "") -> str:
    """Signed in, but reading the profile (GET /me) failed."""
    if status == 0:
        return _compose("Could not reach Spotify to read your profile.", network_error, [])
    error = data.get("error") if isinstance(data, dict) else None
    message = error.get("message", "") if isinstance(error, dict) else str(error or "")
    causes = []
    if status == 403:
        causes = [
            "add your Spotify account to the app's User Management list in the Developer Dashboard",
            "the app's owner needs Spotify Premium",
            "Spotify has had intermittent 403s for Development-mode apps: try again later",
        ]
    elif status == 429:
        causes = ["Spotify is limiting requests for this app: wait a while and try again"]
    elif status >= 500:
        causes = ["Spotify may be having problems: try again in a few minutes"]
    return _compose(
        "Signed in, but could not read your Spotify profile.", _said(message, status=status), causes
    )


def api_message(data) -> str:
    """Spotify's own words from a Web API error body ({"error": {...}})."""
    error = data.get("error") if isinstance(data, dict) else None
    if isinstance(error, dict):
        return str(error.get("message") or "")
    return str(error or "")


def is_scope_error(status: int, data) -> bool:
    return status == 403 and "scope" in api_message(data).lower()


def api_error(status: int, data, network_error: str = "") -> str:
    """One line for a failed Web API call, e.g. in a save notification."""
    if status == 0:
        return f"no reply from Spotify ({network_error or 'network error'})"
    text = f"HTTP {status}"
    message = api_message(data)
    if message:
        text += f": {message}"
    if is_scope_error(status, data):
        text += ". Reconnect Spotify from the KEXP menu to grant the missing permission"
    elif status == 403:
        text += ". Is your account listed under User Management in the Developer Dashboard?"
    elif status == 429:
        text += ". Spotify is limiting requests; try again later"
    return text
