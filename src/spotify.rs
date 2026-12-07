//! Spotify: save songs to a "KEXP Favorites" playlist.
//!
//! Sign-in uses Spotify's Authorization Code flow, with PKCE as OAuth 2.1
//! recommends (Spotify returned server_error to sign-ins without it). Each
//! user registers their own Spotify app (Spotify's development mode requires
//! it) and pastes its Client ID and Client Secret into the app. The browser
//! returns to a listener on http://127.0.0.1:<random port>/callback, with a
//! random `state` that must match; the code is then exchanged for tokens,
//! authenticated with the app's credentials (HTTP Basic), and the refresh
//! token is renewed the same way.
//!
//! The scopes asked for let the app create the playlist and add to it,
//! private or public, and read it back to avoid duplicates. A stored sign-in
//! that lacks any of them counts as disconnected, so the user is asked to
//! connect again.
//!
//! Credentials and tokens are kept in ~/.config/kexp/spotify.json, readable
//! only by the user.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

use crate::config::config_dir;
use crate::rt;
use crate::spotify_errors::{api_error, authorize_error, is_scope_error, profile_error, token_error};
use crate::spotify_match::{best_match, search_queries, track_key};
use crate::tracks::Track;

pub const AUTHORIZE_URL: &str = "https://accounts.spotify.com/authorize";
pub const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";
pub const API: &str = "https://api.spotify.com/v1";
/// Create and update playlists (private or public), and read them back.
pub const SCOPES: &[&str] = &[
    "playlist-modify-private",
    "playlist-modify-public",
    "playlist-read-private",
    "user-read-private", // the account's country, for search with market=from_token
];
pub const REDIRECT_TO_REGISTER: &str = "http://127.0.0.1/callback"; // Spotify adds the port at sign-in
pub const PLAYLIST_NAME: &str = "KEXP Favorites";
const PLAYLIST_DESCRIPTION: &str = "Songs saved while listening to KEXP 90.3 FM.";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(15 * 60); // time to approve (and maybe paste)
const SEARCH_LIMIT: u32 = 10; // Spotify's maximum

#[derive(Clone, Debug, PartialEq)]
pub struct SaveResult {
    pub ok: bool,
    /// Notification heading.
    pub title: String,
    pub detail: String,
}

impl SaveResult {
    fn new(ok: bool, title: impl Into<String>, detail: impl Into<String>) -> Self {
        SaveResult { ok, title: title.into(), detail: detail.into() }
    }
}

pub enum SpotifyEvent {
    /// Sign-in, sign-out, and after each save.
    State,
    /// A sign-in finished: ok, message.
    Login(bool, String),
}

/// spotify.json: client id, tokens, user, playlist and saved songs.
struct Store {
    path: PathBuf,
    data: Map<String, Value>,
}

impl Store {
    fn load(path: PathBuf) -> Self {
        let mut data = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        if !data.get("saved").is_some_and(Value::is_object) {
            data.insert("saved".into(), json!({}));
        }
        Store { path, data }
    }

    fn str(&self, key: &str) -> String {
        self.data.get(key).and_then(Value::as_str).unwrap_or("").to_string()
    }

    fn set(&mut self, key: &str, value: Value) {
        self.data.insert(key.into(), value);
    }

    fn save(&self) {
        let result = (|| -> std::io::Result<()> {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = self.path.with_extension("tmp");
            let mut file =
                std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
            file.write_all(serde_json::to_string_pretty(&self.data)?.as_bytes())?;
            drop(file);
            std::fs::rename(&tmp, &self.path)
        })();
        if let Err(err) = result {
            log::warn!("could not save {}: {err}", self.path.display());
        }
    }
}

fn random_token(bytes: usize) -> String {
    let data: Vec<u8> = (0..bytes).map(|_| rand::random::<u8>()).collect();
    URL_SAFE_NO_PAD.encode(data)
}

/// (code_verifier, S256 code_challenge) for one sign-in.
pub fn pkce_pair() -> (String, String) {
    let verifier: String = random_token(64).chars().take(128).collect();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

/// The Authorization header value for Spotify's token endpoint.
pub fn basic_auth(client_id: &str, client_secret: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("{client_id}:{client_secret}")))
}

pub fn has_scopes(granted: &str) -> bool {
    let granted: HashSet<&str> = granted.split_whitespace().collect();
    SCOPES.iter().all(|s| granted.contains(s))
}

fn now_s() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#x27;")
}

fn done_page(heading: &str, text: &str) -> String {
    format!(
        "<!doctype html><meta charset=\"utf-8\"><title>KEXP</title>\n\
         <style>body{{font:16px system-ui;margin:4em auto;max-width:32em;color:CanvasText;\n\
         background:Canvas}}p{{white-space:pre-line}}</style><h1>{heading}</h1><p>{}</p>",
        html_escape(text)
    )
}

/// Query parameters as Python's parse_qs gives them: first value, no blanks.
fn query_params(query: &str) -> HashMap<String, String> {
    let mut params = HashMap::new();
    for (key, value) in url::form_urlencoded::parse(query.trim().as_bytes()) {
        if !value.is_empty() {
            params.entry(key.into_owned()).or_insert_with(|| value.into_owned());
        }
    }
    params
}

/// Where the services live (tests point these at a fake server).
#[derive(Clone)]
pub struct Urls {
    pub authorize: String,
    pub token: String,
    pub api: String,
}

impl Default for Urls {
    fn default() -> Self {
        Urls { authorize: AUTHORIZE_URL.into(), token: TOKEN_URL.into(), api: API.into() }
    }
}

struct Login {
    state: String,
    redirect: String,
    client_id: String,
    client_secret: String,
    verifier: String,
    exchanging: bool,
    server: tokio::task::AbortHandle,
}

struct Reply {
    status: u16,
    data: Option<Value>,
    retry_after: u64,
    network_error: String,
}

struct Inner {
    http: reqwest::Client,
    urls: Urls,
    store: RefCell<Store>,
    login: RefCell<Option<Login>>,
    login_generation: Cell<u64>,
    refresh_lock: futures::lock::Mutex<()>,
    playlist_uris: RefCell<Option<HashSet<String>>>, // loaded once per session
    last_api_error: RefCell<String>,                 // explanation of the last failed Web API call
    on_event: Box<dyn Fn(SpotifyEvent)>,
    browser: Box<dyn Fn(&str)>,
}

#[derive(Clone)]
pub struct Spotify(Rc<Inner>);

impl Spotify {
    pub fn new(on_event: impl Fn(SpotifyEvent) + 'static) -> Self {
        Self::with_options(Urls::default(), config_dir().join("spotify.json"), on_event, |url| {
            if let Err(err) = open::that_detached(url) {
                log::warn!("could not open the browser: {err}");
            }
        })
    }

    pub fn with_options(
        urls: Urls,
        store: PathBuf,
        on_event: impl Fn(SpotifyEvent) + 'static,
        browser: impl Fn(&str) + 'static,
    ) -> Self {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(15)).build().expect("HTTP client");
        Spotify(Rc::new(Inner {
            http,
            urls,
            store: RefCell::new(Store::load(store)),
            login: RefCell::new(None),
            login_generation: Cell::new(0),
            refresh_lock: futures::lock::Mutex::new(()),
            playlist_uris: RefCell::new(None),
            last_api_error: RefCell::new(String::new()),
            on_event: Box::new(on_event),
            browser: Box::new(browser),
        }))
    }

    fn emit(&self, event: SpotifyEvent) {
        (self.0.on_event)(event)
    }

    fn store_str(&self, key: &str) -> String {
        self.0.store.borrow().str(key)
    }

    // --- state ---------------------------------------------------------------

    pub fn client_id(&self) -> String {
        self.store_str("client_id")
    }

    pub fn client_secret(&self) -> String {
        self.store_str("client_secret")
    }

    /// Signed in with the credentials and permissions saving needs.
    pub fn connected(&self) -> bool {
        !self.store_str("refresh_token").is_empty()
            && !self.client_secret().is_empty()
            && has_scopes(&self.store_str("scope"))
    }

    /// Signed in before, but without a Client Secret or playlist scopes.
    pub fn needs_reconnect(&self) -> bool {
        !self.store_str("refresh_token").is_empty() && !self.connected()
    }

    pub fn display_name(&self) -> String {
        let name = self.store_str("display_name");
        if name.is_empty() { self.store_str("user_id") } else { name }
    }

    pub fn playlist_url(&self) -> String {
        let id = self.store_str("playlist_id");
        if id.is_empty() { String::new() } else { format!("https://open.spotify.com/playlist/{id}") }
    }

    pub fn is_saved(&self, track: Option<&Track>) -> bool {
        track.is_some_and(|t| {
            !t.airbreak && self.0.store.borrow().data.get("saved").is_some_and(|s| s.get(track_key(t)).is_some())
        })
    }

    pub fn signing_in(&self) -> bool {
        self.0.login.borrow().is_some()
    }

    // --- sign-in -------------------------------------------------------------

    /// Open the browser at Spotify's consent page.
    pub fn sign_in(&self, client_id: &str, client_secret: &str) {
        self.cancel_login();
        let (client_id, client_secret) = (client_id.trim().to_string(), client_secret.trim().to_string());
        let listener = match std::net::TcpListener::bind(("127.0.0.1", 0)) {
            Ok(listener) => listener,
            Err(err) => {
                log::warn!("spotify sign-in: no local port: {err}");
                self.emit(SpotifyEvent::Login(false, "Could not open a local port for the sign-in.".into()));
                return;
            }
        };
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        let redirect = format!("http://127.0.0.1:{port}/callback");
        let state = random_token(16);
        let (verifier, challenge) = pkce_pair();

        // The listener answers each browser request with what complete_sign_in says.
        let (tx, mut rx) = mpsc::unbounded_channel::<(String, oneshot::Sender<(bool, String)>)>();
        let _ = listener.set_nonblocking(true);
        let server = rt::runtime().spawn(serve(listener, tx)).abort_handle();
        let me = self.clone();
        rt::spawn_local(async move {
            while let Some((query, reply)) = rx.recv().await {
                let _ = reply.send(me.complete_sign_in(&query));
            }
        });

        let generation = self.0.login_generation.get() + 1;
        self.0.login_generation.set(generation);
        let me = self.clone();
        rt::spawn_local(async move {
            rt::sleep(LOGIN_TIMEOUT).await;
            if me.0.login_generation.get() == generation {
                me.finish_login(false, "Sign-in timed out.".into());
            }
        });

        *self.0.login.borrow_mut() = Some(Login {
            state: state.clone(),
            redirect: redirect.clone(),
            client_id: client_id.clone(),
            client_secret: client_secret.clone(),
            verifier,
            exchanging: false,
            server,
        });
        {
            let mut store = self.0.store.borrow_mut();
            store.set("client_id", json!(client_id));
            store.set("client_secret", json!(client_secret));
            store.save();
        }
        let url = url::Url::parse_with_params(
            &self.0.urls.authorize,
            &[
                ("client_id", client_id.as_str()),
                ("response_type", "code"),
                ("redirect_uri", redirect.as_str()),
                ("scope", &SCOPES.join(" ")),
                ("state", state.as_str()),
                ("code_challenge_method", "S256"),
                ("code_challenge", challenge.as_str()),
            ],
        )
        .expect("authorize URL");
        log::info!("spotify sign-in: waiting for the browser at {redirect}");
        (self.0.browser)(url.as_str());
    }

    pub fn sign_out(&self) {
        // The app's Client ID and Secret stay, for reconnecting.
        {
            let mut store = self.0.store.borrow_mut();
            for key in ["access_token", "refresh_token", "expires_at", "scope", "user_id", "display_name", "playlist_id"] {
                store.data.remove(key);
            }
            store.set("saved", json!({}));
            store.save();
        }
        *self.0.playlist_uris.borrow_mut() = None;
        self.emit(SpotifyEvent::State);
    }

    /// Finish the sign-in from where Spotify sent the browser: the callback's
    /// query string, or the whole address pasted from the browser when it
    /// could not reach the app. Returns (ok, message).
    pub fn complete_sign_in(&self, redirected: &str) -> (bool, String) {
        let (state, exchanging) = match &*self.0.login.borrow() {
            None => return (false, "No sign-in is waiting. Choose Connect in KEXP to start again.".into()),
            Some(login) => (login.state.clone(), login.exchanging),
        };
        let redirected = redirected.trim();
        let query = if redirected.contains('?') {
            url::Url::parse(redirected).ok().and_then(|u| u.query().map(str::to_string)).unwrap_or_else(|| {
                redirected.split_once('?').map(|(_, q)| q.split('#').next().unwrap_or("").to_string()).unwrap_or_default()
            })
        } else {
            redirected.to_string()
        };
        let params = query_params(&query);
        if exchanging {
            // The same answer again (reload, paste after redirect).
            return (true, "KEXP is already finishing the sign-in. Return to KEXP.".into());
        }
        if params.get("state") != Some(&state) {
            log::warn!("spotify callback with a wrong or missing state");
            if params.contains_key("code") || params.contains_key("error") {
                return (false, "This answer is from an older sign-in. Choose Connect again.".into());
            }
            return (false, "That address doesn't contain Spotify's answer.".into());
        }
        let Some(code) = params.get("code").cloned() else {
            let message = authorize_error(&params);
            self.finish_login(false, message.clone());
            return (false, message);
        };
        if let Some(login) = &mut *self.0.login.borrow_mut() {
            login.exchanging = true;
        }
        let me = self.clone();
        rt::spawn_local(async move { me.exchange_code(code).await });
        (true, "You can close this tab and return to KEXP.".into())
    }

    async fn exchange_code(&self, code: String) {
        let Some((redirect, verifier, auth)) = self
            .0
            .login
            .borrow()
            .as_ref()
            .map(|l| (l.redirect.clone(), l.verifier.clone(), basic_auth(&l.client_id, &l.client_secret)))
        else {
            return;
        };
        let form = [
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("code_verifier", verifier.as_str()),
        ];
        let reply = self.post_form(&form, auth).await;
        let data = reply.data.as_ref();
        let token = data.and_then(|d| d.get("access_token"));
        if reply.status != 200 || token.is_none() {
            self.finish_login(false, token_error(reply.status, data, &reply.network_error));
            return;
        }
        let granted = data.and_then(|d| d.get("scope")).and_then(Value::as_str).unwrap_or("").to_string();
        if !has_scopes(&granted) {
            let have: HashSet<&str> = granted.split_whitespace().collect();
            let mut missing: Vec<&str> = SCOPES.iter().copied().filter(|s| !have.contains(s)).collect();
            missing.sort();
            let granted = if granted.is_empty() { "(none)".to_string() } else { granted };
            self.finish_login(
                false,
                format!(
                    "Spotify did not grant the playlist permissions KEXP needs.\n\
                     Missing: {}\nGranted: {granted}\nThings to check:\n\
                     • approve all permissions on Spotify's page\n\
                     • make sure the app has Web API ticked in the Developer Dashboard",
                    missing.join(", ")
                ),
            );
            return;
        }
        self.store_tokens(reply.data.as_ref().unwrap());
        let (status, data) = self.api("GET", "/me", &[], None).await;
        match data.clone().filter(|d| status == 200 && d.is_object()) {
            Some(me) => {
                {
                    let mut store = self.0.store.borrow_mut();
                    store.set("user_id", me.get("id").cloned().unwrap_or(Value::Null));
                    store.set("display_name", json!(me.get("display_name").and_then(Value::as_str).unwrap_or("")));
                    store.save();
                }
                self.finish_login(true, format!("Connected as {}.", self.display_name()));
            }
            None => {
                let network = if status == 0 { self.last_error() } else { String::new() };
                self.finish_login(false, profile_error(status, data.as_ref(), &network));
            }
        }
    }

    fn finish_login(&self, ok: bool, mut message: String) {
        let Some((client, redirect)) = self.0.login.borrow().as_ref().map(|l| (l.client_id.clone(), l.redirect.clone()))
        else {
            return;
        };
        if !ok {
            let head: String = client.chars().take(6).collect();
            let tail: String = client.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
            message += &format!("\nDetails: redirect URI {redirect} · Client ID {head}…{tail}");
            log::warn!("spotify sign-in failed:\n{message}");
        }
        if !ok && !self.connected() {
            self.0.store.borrow_mut().data.remove("access_token");
        }
        self.cancel_login();
        log::info!("spotify sign-in: {message}");
        self.emit(SpotifyEvent::State);
        self.emit(SpotifyEvent::Login(ok, message));
    }

    fn cancel_login(&self) {
        if let Some(login) = self.0.login.borrow_mut().take() {
            login.server.abort();
        }
        self.0.login_generation.set(self.0.login_generation.get() + 1);
    }

    // --- tokens --------------------------------------------------------------

    fn store_tokens(&self, data: &Value) {
        let mut store = self.0.store.borrow_mut();
        store.set("access_token", data["access_token"].clone());
        let expires_in = data.get("expires_in").and_then(Value::as_f64).unwrap_or(3600.0);
        store.set("expires_at", json!(now_s() + expires_in));
        if let Some(refresh) = data.get("refresh_token").filter(|r| r.as_str().is_some_and(|r| !r.is_empty())) {
            store.set("refresh_token", refresh.clone());
        }
        if let Some(scope) = data.get("scope").filter(|s| s.as_str().is_some_and(|s| !s.is_empty())) {
            store.set("scope", scope.clone());
        }
        store.save();
    }

    fn valid_token(&self) -> Option<String> {
        let store = self.0.store.borrow();
        let token = store.str("access_token");
        let expires = store.data.get("expires_at").and_then(Value::as_f64).unwrap_or(0.0);
        (!token.is_empty() && expires - 60.0 > now_s()).then_some(token)
    }

    async fn token(&self) -> Option<String> {
        if let Some(token) = self.valid_token() {
            return Some(token);
        }
        if !self.connected() {
            return None;
        }
        // One refresh at a time; the others wait and use its result.
        let _guard = self.0.refresh_lock.lock().await;
        if let Some(token) = self.valid_token() {
            return Some(token);
        }
        let refresh = self.store_str("refresh_token");
        let auth = basic_auth(&self.client_id(), &self.client_secret());
        let reply = self.post_form(&[("grant_type", "refresh_token"), ("refresh_token", &refresh)], auth).await;
        match reply.data.as_ref().filter(|d| reply.status == 200 && d.get("access_token").is_some()) {
            Some(data) => {
                self.store_tokens(data);
                self.valid_token().or_else(|| data["access_token"].as_str().map(str::to_string))
            }
            None => {
                if matches!(reply.status, 400 | 401) {
                    // Refresh token revoked or app removed.
                    log::warn!("spotify refresh rejected; signing out");
                    self.sign_out();
                }
                None
            }
        }
    }

    // --- HTTP ----------------------------------------------------------------

    async fn send(&self, request: reqwest::RequestBuilder) -> Reply {
        rt::run(async move {
            let response = match request.send().await {
                Ok(response) => response,
                Err(err) => {
                    let url = err.url().map(|u| u.path().to_string()).unwrap_or_default();
                    log::warn!("spotify {url} -> no reply: {err}");
                    return Reply { status: 0, data: None, retry_after: 0, network_error: err.to_string() };
                }
            };
            let status = response.status().as_u16();
            let path = response.url().path().to_string();
            let retry_after = response
                .headers()
                .get("Retry-After")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0);
            let body = response.bytes().await.unwrap_or_default();
            let data: Option<Value> = serde_json::from_slice(&body).ok();
            if status >= 400 {
                let detail = data.as_ref().and_then(|d| d.get("error")).map(|e| e.to_string()).unwrap_or_default();
                log::warn!("spotify {path} -> {status} {detail}");
            }
            Reply { status, data, retry_after, network_error: String::new() }
        })
        .await
    }

    async fn post_form(&self, form: &[(&str, &str)], authorization: String) -> Reply {
        let body = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(form).finish();
        let request = self
            .0
            .http
            .post(&self.0.urls.token)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Authorization", authorization)
            .body(body);
        self.send(request).await
    }

    /// Call the Web API: (status, json). Refreshes the token on 401 and waits
    /// out one rate limit (429) before giving up.
    async fn api(&self, method: &str, path: &str, params: &[(&str, String)], body: Option<Value>) -> (u16, Option<Value>) {
        let mut attempt = 0;
        loop {
            let Some(token) = self.token().await else {
                return (401, Some(json!({"error": "not signed in"})));
            };
            let mut url = url::Url::parse(&format!("{}{path}", self.0.urls.api)).expect("API URL");
            if !params.is_empty() {
                url.query_pairs_mut().extend_pairs(params.iter().map(|(k, v)| (*k, v.as_str())));
            }
            let method = reqwest::Method::from_bytes(method.as_bytes()).expect("HTTP method");
            let mut request = self.0.http.request(method.clone(), url).header("Authorization", format!("Bearer {token}"));
            if let Some(body) = &body {
                request = request.json(body);
            }
            let reply = self.send(request).await;
            if reply.status == 401 && attempt == 0 {
                self.0.store.borrow_mut().data.remove("access_token");
                attempt += 1;
                continue;
            }
            if reply.status == 429 && attempt == 0 && reply.retry_after <= 30 {
                rt::sleep(Duration::from_secs(reply.retry_after.max(1))).await;
                attempt += 1;
                continue;
            }
            if reply.status >= 400 || reply.status == 0 {
                let error = api_error(reply.status, reply.data.as_ref(), &reply.network_error);
                log::warn!("spotify {method} {path} failed: {error}");
                *self.0.last_api_error.borrow_mut() = error;
            }
            if is_scope_error(reply.status, reply.data.as_ref()) {
                // The sign-in lacks a permission: ask for a reconnect.
                {
                    let mut store = self.0.store.borrow_mut();
                    store.data.remove("scope");
                    store.save();
                }
                self.emit(SpotifyEvent::State);
            }
            return (reply.status, reply.data);
        }
    }

    // --- saving --------------------------------------------------------------

    fn last_error(&self) -> String {
        self.0.last_api_error.borrow().clone()
    }

    /// Find `track` on Spotify and add it to the KEXP Favorites playlist.
    pub async fn save(&self, track: Track) -> SaveResult {
        let label = track.label();
        if track.airbreak {
            return SaveResult::new(false, "Nothing to save", "No song is playing right now.");
        }
        if !self.connected() {
            return SaveResult::new(false, "Spotify is not connected", "Connect it from the KEXP menu.");
        }
        if self.is_saved(Some(&track)) {
            return SaveResult::new(true, format!("Already in {PLAYLIST_NAME}"), label);
        }
        for query in search_queries(&track) {
            let params = [
                ("q", query),
                ("type", "track".to_string()),
                ("limit", SEARCH_LIMIT.to_string()),
                ("market", "from_token".to_string()),
            ];
            let (status, data) = self.api("GET", "/search", &params, None).await;
            if status != 200 {
                return SaveResult::new(false, "Spotify search failed", format!("{label}\n{}", self.last_error()));
            }
            let items = data
                .as_ref()
                .and_then(|d| d.get("tracks"))
                .and_then(|t| t.get("items"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if let Some(found) = best_match(&track, &items) {
                return self.add(&track, found.clone(), &label).await;
            }
        }
        SaveResult::new(false, "Not found on Spotify", label)
    }

    async fn add(&self, track: &Track, found: Value, label: &str) -> SaveResult {
        let uri = found["uri"].as_str().unwrap_or("").to_string();
        for retried in [false, true] {
            let Some(playlist_id) = self.playlist().await else {
                return SaveResult::new(false, format!("Could not open {PLAYLIST_NAME}"), format!("{label}\n{}", self.last_error()));
            };
            let uris = self.playlist_uris(&playlist_id).await;
            if uris.contains(&uri) {
                // Saved earlier, e.g. before a reconnect.
                self.remember(track, &uri);
                return SaveResult::new(true, format!("Already in {PLAYLIST_NAME}"), label);
            }
            let (status, _) =
                self.api("POST", &format!("/playlists/{playlist_id}/items"), &[], Some(json!({"uris": [uri]}))).await;
            if matches!(status, 403 | 404) && !retried {
                // Playlist deleted or not ours any more.
                self.0.store.borrow_mut().data.remove("playlist_id");
                *self.0.playlist_uris.borrow_mut() = None;
                continue;
            }
            if !matches!(status, 200 | 201) {
                return SaveResult::new(false, format!("Could not save to {PLAYLIST_NAME}"), format!("{label}\n{}", self.last_error()));
            }
            if let Some(uris) = &mut *self.0.playlist_uris.borrow_mut() {
                uris.insert(uri.clone());
            }
            self.remember(track, &uri);
            let artists: Vec<&str> = found
                .get("artists")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(|a| a.get("name").and_then(Value::as_str).unwrap_or("")).collect())
                .unwrap_or_default();
            let name = found.get("name").and_then(Value::as_str).unwrap_or("");
            return SaveResult::new(true, format!("Saved to {PLAYLIST_NAME}"), format!("{name} — {}", artists.join(", ")));
        }
        unreachable!("the loop returns on its second pass")
    }

    fn remember(&self, track: &Track, uri: &str) {
        {
            let mut store = self.0.store.borrow_mut();
            if let Some(saved) = store.data.get_mut("saved").and_then(Value::as_object_mut) {
                saved.insert(track_key(track), json!(uri));
            }
            store.save();
        }
        self.emit(SpotifyEvent::State);
    }

    /// The track URIs already in the playlist (read once, then kept up to date).
    async fn playlist_uris(&self, playlist_id: &str) -> HashSet<String> {
        if let Some(uris) = &*self.0.playlist_uris.borrow() {
            return uris.clone();
        }
        let mut found = HashSet::new();
        let mut offset = 0;
        loop {
            let params = [("limit", "50".to_string()), ("offset", offset.to_string())];
            let (status, data) = self.api("GET", &format!("/playlists/{playlist_id}/items"), &params, None).await;
            let Some(data) = data.filter(|d| status == 200 && d.is_object()) else {
                return found; // unknown contents: fall back to adding
            };
            for entry in data.get("items").and_then(Value::as_array).into_iter().flatten() {
                // Feb 2026 API: entries hold "item"; older responses used "track".
                let obj = entry.get("item").filter(|v| v.is_object()).or_else(|| entry.get("track"));
                if let Some(uri) = obj.and_then(|o| o.get("uri")).and_then(Value::as_str) {
                    found.insert(uri.to_string());
                }
            }
            if data.get("next").is_some_and(|n| !n.is_null()) {
                offset += 50;
            } else {
                *self.0.playlist_uris.borrow_mut() = Some(found.clone());
                return found;
            }
        }
    }

    /// The KEXP Favorites playlist id: remembered, found, or created.
    async fn playlist(&self) -> Option<String> {
        let id = self.store_str("playlist_id");
        if !id.is_empty() {
            return Some(id);
        }
        let user = self.store_str("user_id");
        let mut offset = 0;
        loop {
            let params = [("limit", "50".to_string()), ("offset", offset.to_string())];
            let (status, data) = self.api("GET", "/me/playlists", &params, None).await;
            let data = data.filter(|d| status == 200 && d.is_object())?;
            for playlist in data.get("items").and_then(Value::as_array).into_iter().flatten() {
                let owner = playlist.get("owner").and_then(|o| o.get("id")).and_then(Value::as_str).unwrap_or("");
                let name = playlist.get("name").and_then(Value::as_str);
                if name == Some(PLAYLIST_NAME) && owner == user
                    && let Some(id) = playlist.get("id").and_then(Value::as_str)
                {
                    self.set_playlist(id);
                    return Some(id.to_string());
                }
            }
            if data.get("next").is_some_and(|n| !n.is_null()) {
                offset += 50;
                continue;
            }
            let body = json!({"name": PLAYLIST_NAME, "public": false, "description": PLAYLIST_DESCRIPTION});
            let (status, data) = self.api("POST", "/me/playlists", &[], Some(body)).await;
            let id = data
                .filter(|_| matches!(status, 200 | 201))
                .and_then(|d| d.get("id").and_then(Value::as_str).map(str::to_string))
                .filter(|id| !id.is_empty())?;
            log::info!("created spotify playlist {id}");
            self.set_playlist(&id);
            return Some(id);
        }
    }

    fn set_playlist(&self, id: &str) {
        let mut store = self.0.store.borrow_mut();
        store.set("playlist_id", json!(id));
        store.save();
    }
}

/// The sign-in listener: answers browser requests to /callback.
async fn serve(listener: std::net::TcpListener, tx: mpsc::UnboundedSender<(String, oneshot::Sender<(bool, String)>)>) {
    let listener = match tokio::net::TcpListener::from_std(listener) {
        Ok(listener) => listener,
        Err(err) => {
            log::warn!("spotify sign-in listener: {err}");
            return;
        }
    };
    loop {
        let Ok((mut socket, _)) = listener.accept().await else { continue };
        let tx = tx.clone();
        // Browsers may open several connections.
        tokio::spawn(async move {
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            while !buffer.windows(4).any(|w| w == b"\r\n\r\n") && buffer.len() < 16_384 {
                match socket.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                }
            }
            let line = String::from_utf8_lossy(&buffer);
            let target = line.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/").to_string();
            let (path, query) = target.split_once('?').unwrap_or((&target, ""));
            let (status, body) = if path != "/callback" {
                ("404 Not Found", String::new()) // e.g. /favicon.ico
            } else {
                let (reply_tx, reply_rx) = oneshot::channel();
                let answer = if tx.send((query.to_string(), reply_tx)).is_ok() {
                    reply_rx.await.unwrap_or((false, "KEXP stopped waiting for this sign-in.".into()))
                } else {
                    (false, "KEXP stopped waiting for this sign-in.".into())
                };
                let heading = if answer.0 { "Finishing sign-in…" } else { "Spotify sign-in failed" };
                ("200 OK", done_page(heading, &answer.1))
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.shutdown().await;
        });
    }
}

#[cfg(test)]
mod tests;
