//! Spotify sign-in (Authorization Code flow) and saving, against a fake
//! Spotify accounts service and Web API on 127.0.0.1.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::executor::LocalPool;
use futures::task::LocalSpawnExt;
use serde_json::{Value, json};

use super::*;

const CLIENT_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CLIENT_SECRET: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[derive(Default)]
struct FakeState {
    token_requests: Vec<(HashMap<String, String>, String)>,
    created: Option<Value>,
    added: Vec<Value>,
    expires_in: Option<i64>,
    granted: Option<String>,
    search_scope_error: bool,
    tamper_state: Option<String>,
}

type Shared = Arc<Mutex<FakeState>>;

fn respond(stream: &mut TcpStream, status: u16, body: Value) {
    let body = body.to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

fn handle(mut stream: TcpStream, st: Shared) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("/").to_string());
    let mut headers = HashMap::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((k, v)) = header.split_once(':') {
            headers.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }
    let length: usize = headers.get("content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let path = target.split('?').next().unwrap().to_string();
    let mut st = st.lock().unwrap();
    match (method.as_str(), path.as_str()) {
        ("POST", "/api/token") => {
            let form: HashMap<String, String> =
                url::form_urlencoded::parse(&body).map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
            let auth = headers.get("authorization").cloned().unwrap_or_default();
            st.token_requests.push((form, auth.clone()));
            if auth != basic_auth(CLIENT_ID, CLIENT_SECRET) {
                return respond(&mut stream, 401, json!({"error": "invalid_client"}));
            }
            let n = st.token_requests.len();
            let scope = st.granted.clone().unwrap_or_else(|| SCOPES.join(" "));
            respond(
                &mut stream,
                200,
                json!({"access_token": format!("token-{n}"), "expires_in": st.expires_in.unwrap_or(3600),
                       "refresh_token": "refresh-1", "scope": scope}),
            )
        }
        ("POST", "/v1/me/playlists") => {
            st.created = serde_json::from_slice(&body).ok();
            respond(&mut stream, 201, json!({"id": "pl1"}))
        }
        ("POST", "/v1/playlists/pl1/items") => {
            let uris: Value = serde_json::from_slice(&body).unwrap();
            st.added.push(uris["uris"].clone());
            respond(&mut stream, 201, json!({"snapshot_id": "s"}))
        }
        ("GET", "/v1/me") => respond(&mut stream, 200, json!({"id": "listener", "display_name": "Listener"})),
        ("GET", "/v1/me/playlists") | ("GET", "/v1/playlists/pl1/items") => {
            respond(&mut stream, 200, json!({"items": [], "next": null}))
        }
        ("GET", "/v1/search") => {
            if st.search_scope_error {
                return respond(&mut stream, 403, json!({"error": {"status": 403, "message": "Insufficient client scope"}}));
            }
            let item = json!({"uri": "spotify:track:xyz", "name": "The Emerald Courtyard",
                              "artists": [{"name": "Menahan Street Band"}], "album": {"name": "Illusions"}});
            respond(&mut stream, 200, json!({"tracks": {"items": [item]}}))
        }
        _ => respond(&mut stream, 404, json!({})),
    }
}

/// A plain HTTP GET, as the browser would send after approving access.
fn browser_get(url: &str) {
    let url = url::Url::parse(url).unwrap();
    let target = format!("{}?{}", url.path(), url.query().unwrap_or(""));
    let mut stream = TcpStream::connect((url.host_str().unwrap(), url.port().unwrap())).unwrap();
    write!(stream, "GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").unwrap();
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
}

struct Harness {
    pool: LocalPool,
    state: Shared,
    spotify: Spotify,
    opened: Rc<RefCell<Vec<String>>>,
    logins: Rc<RefCell<Vec<(bool, String)>>>,
    store: std::path::PathBuf,
}

fn temp_store(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("kexp-spotify-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("spotify.json")
}

/// `approve`: whether the fake browser follows the redirect itself.
fn harness(name: &str, approve: bool, setup: impl FnOnce(&mut FakeState)) -> Harness {
    let mut fake = FakeState::default();
    setup(&mut fake);
    let state: Shared = Arc::new(Mutex::new(fake));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let server_state = state.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let st = server_state.clone();
            std::thread::spawn(move || handle(stream, st));
        }
    });

    let pool = LocalPool::new();
    let spawner = pool.spawner();
    rt::set_local_spawner(move |future| spawner.spawn_local(future).unwrap());

    let opened = Rc::new(RefCell::new(Vec::new()));
    let logins = Rc::new(RefCell::new(Vec::new()));
    let urls = Urls { authorize: format!("{base}/authorize"), token: format!("{base}/api/token"), api: format!("{base}/v1") };
    let (browser_opened, browser_state, events) = (opened.clone(), state.clone(), logins.clone());
    let store = temp_store(name);
    let spotify = Spotify::with_options(
        urls,
        store.clone(),
        move |event| {
            if let SpotifyEvent::Login(ok, message) = event {
                events.borrow_mut().push((ok, message));
            }
        },
        move |url| {
            browser_opened.borrow_mut().push(url.to_string());
            if approve {
                let query = query_params(url::Url::parse(url).unwrap().query().unwrap());
                let state = browser_state.lock().unwrap().tamper_state.clone().unwrap_or(query["state"].clone());
                let callback = format!("{}?code=the-code&state={state}", query["redirect_uri"]);
                std::thread::spawn(move || browser_get(&callback));
            }
        },
    );
    Harness { pool, state, spotify, opened, logins, store }
}

impl Harness {
    fn run_until(&mut self, mut done: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(self) {
            self.pool.run_until_stalled();
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn sign_in(&mut self, secret: &str) -> (bool, String) {
        self.spotify.sign_in(CLIENT_ID, secret);
        self.run_until(|h| !h.logins.borrow().is_empty());
        self.logins.borrow()[0].clone()
    }

    fn block_on<T: 'static>(&mut self, future: impl std::future::Future<Output = T> + 'static) -> T {
        let result = Rc::new(RefCell::new(None));
        let slot = result.clone();
        self.pool.spawner().spawn_local(async move { *slot.borrow_mut() = Some(future.await) }).unwrap();
        self.run_until(|_| result.borrow().is_some());
        result.take().unwrap()
    }
}

fn emerald() -> Track {
    Track::new(1, "The Emerald Courtyard", "Menahan Street Band", "Illusions")
}

#[test]
fn authorization_code_flow_with_client_secret() {
    let mut h = harness("flow", true, |_| {});
    let (ok, message) = h.sign_in(CLIENT_SECRET);
    assert!(ok, "{message}");
    assert!(h.spotify.connected() && h.spotify.display_name() == "Listener");

    let opened = h.opened.borrow()[0].clone();
    let query = query_params(url::Url::parse(&opened).unwrap().query().unwrap());
    assert_eq!(query["response_type"], "code");
    let mut scopes: Vec<&str> = query["scope"].split(' ').collect();
    scopes.sort();
    assert_eq!(scopes, ["playlist-modify-private", "playlist-modify-public", "playlist-read-private", "user-read-private"]);
    assert_eq!(query["code_challenge_method"], "S256");
    assert!(!query.contains_key("show_dialog"));

    let state = h.state.lock().unwrap();
    assert_eq!(state.token_requests.len(), 1);
    let (form, auth) = &state.token_requests[0];
    assert_eq!(form["grant_type"], "authorization_code");
    assert_eq!(form["code"], "the-code");
    assert_eq!(form["redirect_uri"], query["redirect_uri"]);
    assert!(!form.contains_key("client_secret")); // sent as HTTP Basic instead
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes()));
    assert_eq!(query["code_challenge"], challenge);
    assert!(auth.starts_with("Basic "));
}

#[test]
fn save_creates_playlist_and_adds_song() {
    let mut h = harness("save", true, |_| {});
    assert!(h.sign_in(CLIENT_SECRET).0);
    let spotify = h.spotify.clone();
    let result = h.block_on(async move { spotify.save(emerald()).await });
    assert!(result.ok, "{result:?}");
    let state = h.state.lock().unwrap();
    assert_eq!(state.created.as_ref().unwrap()["name"], PLAYLIST_NAME);
    assert_eq!(state.created.as_ref().unwrap()["public"], false);
    assert_eq!(state.added, [json!(["spotify:track:xyz"])]);
    drop(state);
    assert!(h.spotify.is_saved(Some(&emerald())));
}

#[test]
fn refresh_uses_client_credentials() {
    let mut h = harness("refresh", true, |s| s.expires_in = Some(0)); // every token is already stale
    assert!(h.sign_in(CLIENT_SECRET).0);
    let spotify = h.spotify.clone();
    h.block_on(async move { spotify.api("GET", "/me", &[], None).await });
    let state = h.state.lock().unwrap();
    let (form, auth) = state.token_requests.last().unwrap();
    let expected: HashMap<String, String> =
        [("grant_type", "refresh_token"), ("refresh_token", "refresh-1")].map(|(k, v)| (k.into(), v.into())).into();
    assert_eq!(*form, expected);
    assert!(auth.starts_with("Basic "));
}

#[test]
fn wrong_secret_is_reported() {
    let mut h = harness("secret", true, |_| {});
    let (ok, message) = h.sign_in(&"c".repeat(32));
    assert!(!ok && message.contains("Client Secret"), "{message}");
    assert!(!h.spotify.connected());
}

#[test]
fn missing_playlist_scope_is_refused() {
    let mut h = harness("scope", true, |s| s.granted = Some("playlist-read-private".into()));
    let (ok, message) = h.sign_in(CLIENT_SECRET);
    assert!(!ok && message.contains("playlist-modify-private"), "{message}");
    assert!(!h.spotify.connected());
}

#[test]
fn state_mismatch_is_refused() {
    let mut h = harness("state", true, |s| s.tamper_state = Some("forged".into()));
    h.spotify.sign_in(CLIENT_ID, CLIENT_SECRET);
    let until = Instant::now() + Duration::from_millis(1000); // let the forged callback arrive
    h.run_until(|_| Instant::now() > until);
    // Refused without a token request, and the real answer can still come.
    assert!(h.state.lock().unwrap().token_requests.is_empty());
    assert!(h.spotify.signing_in() && !h.spotify.connected());
}

#[test]
fn old_pkce_sign_in_needs_reconnect() {
    let h = harness("old", false, |_| {});
    std::fs::write(&h.store, json!({"client_id": CLIENT_ID, "refresh_token": "old", "saved": {}}).to_string()).unwrap();
    let spotify = Spotify::with_options(Urls::default(), h.store.clone(), |_| {}, |_| {});
    assert!(!spotify.connected() && spotify.needs_reconnect());
}

#[test]
fn finish_by_pasting_the_address() {
    // The browser couldn't reach the app: the user pastes the address.
    let mut h = harness("paste", false, |_| {});
    h.spotify.sign_in(CLIENT_ID, CLIENT_SECRET);
    assert!(h.spotify.signing_in());
    let opened = h.opened.borrow()[0].clone();
    let query = query_params(url::Url::parse(&opened).unwrap().query().unwrap());
    let pasted = format!("{}?code=the-code&state={}", query["redirect_uri"], query["state"]);
    assert!(!h.spotify.complete_sign_in("http://127.0.0.1:1/callback?code=x&state=forged").0);
    assert!(h.spotify.complete_sign_in(&format!("  {pasted}\n")).0);
    assert!(h.spotify.complete_sign_in(&pasted).0); // duplicate: ignored, no 2nd exchange
    h.run_until(|h| !h.logins.borrow().is_empty());
    let (ok, message) = h.logins.borrow()[0].clone();
    assert!(ok, "{message}");
    assert!(h.spotify.connected());
    assert_eq!(h.state.lock().unwrap().token_requests.len(), 1);
}

#[test]
fn scope_error_asks_for_reconnect() {
    let mut h = harness("scope403", true, |_| {});
    assert!(h.sign_in(CLIENT_SECRET).0);
    h.state.lock().unwrap().search_scope_error = true;
    let spotify = h.spotify.clone();
    let result = h.block_on(async move { spotify.save(emerald()).await });
    assert!(!result.ok);
    assert!(result.detail.contains("Insufficient client scope"), "{}", result.detail);
    assert!(result.detail.contains("Reconnect"));
    assert!(!h.spotify.connected() && h.spotify.needs_reconnect());
}
