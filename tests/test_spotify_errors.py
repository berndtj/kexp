from kexp.spotify_errors import (
    api_error,
    authorize_error,
    is_scope_error,
    profile_error,
    token_error,
)


def test_server_error_explains_likely_causes():
    for code in ("server_error", "server-error", "SERVER_ERROR"):
        message = authorize_error({"error": code})
        assert "Spotify said: " + code in message
        assert "Premium" in message and "User Management" in message
        assert "one Development-mode app" in message


def test_authorize_error_includes_spotify_description():
    message = authorize_error({"error": "access_denied", "error_description": "user said no"})
    assert "Spotify said: access_denied — user said no" in message
    assert "declined" in message


def test_unknown_authorize_error_still_explained():
    message = authorize_error({"error": "something_new"})
    assert "something_new" in message and "Things to check" in message


def test_token_errors():
    message = token_error(
        400, {"error": "invalid_client", "error_description": "Invalid client secret"}
    )
    assert "HTTP 400, invalid_client — Invalid client secret" in message
    assert "Client Secret" in message
    assert "single-use" in token_error(400, {"error": "invalid_grant"})
    assert "try again" in token_error(503, None)
    message = token_error(0, None, "Host accounts.spotify.com not found")
    assert "Could not reach Spotify" in message and "not found" in message


def test_profile_errors():
    message = profile_error(403, {"error": {"status": 403, "message": "Forbidden"}})
    assert "HTTP 403, Forbidden" in message and "User Management" in message
    assert "limiting" in profile_error(429, None)


def test_api_errors():
    scope = {"error": {"status": 403, "message": "Insufficient client scope"}}
    assert is_scope_error(403, scope) and not is_scope_error(403, {"error": "Forbidden"})
    assert api_error(403, scope).startswith("HTTP 403: Insufficient client scope. Reconnect")
    assert "User Management" in api_error(403, {"error": {"message": "Forbidden"}})
    assert "limiting" in api_error(429, None)
    assert api_error(0, None, "Connection refused") == "no reply from Spotify (Connection refused)"
