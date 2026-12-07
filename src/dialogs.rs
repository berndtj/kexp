//! The 'Connect Spotify' dialog (one-time setup of the user's Spotify app),
//! the About box, and the start-up error box.

use std::sync::LazyLock;

use regex::Regex;
use slint::{ComponentHandle, SharedString};

use crate::spotify::{REDIRECT_TO_REGISTER, Spotify};
use crate::ui::{AboutDialog, Icons, SpotifyDialog, Theme};
use crate::window::apply_theme_to;
use crate::VERSION;

static CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9a-fA-F]{32}$").unwrap());

pub struct SpotifyDialogCtl {
    ui: SpotifyDialog,
    spotify: Spotify,
}

fn valid(ui: &SpotifyDialog) -> bool {
    CREDENTIAL.is_match(ui.get_client_id().trim()) && CREDENTIAL.is_match(ui.get_client_secret().trim())
}

impl SpotifyDialogCtl {
    pub fn save_snapshot(&self, path: &std::path::Path) {
        crate::window::save_snapshot(self.ui.window(), path);
    }

    pub fn new(spotify: Spotify) -> Self {
        let ui = SpotifyDialog::new().expect("Spotify dialog");
        apply_theme_to(&ui.global::<Theme>(), &ui.global::<Icons>());
        ui.set_redirect_uri(REDIRECT_TO_REGISTER.into());
        ui.set_client_id(spotify.client_id().into());
        ui.set_client_secret(spotify.client_secret().into());
        ui.set_paste_visible(spotify.signing_in());
        if spotify.needs_reconnect() {
            ui.set_status(
                "Your Spotify sign-in is missing a permission KEXP needs (KEXP now also reads your \
                 account's country, to find songs available to you). Please connect again."
                    .into(),
            );
        }
        ui.set_connect_enabled(valid(&ui));

        ui.on_open_link(|url| {
            if let Err(err) = open::that_detached(url.as_str()) {
                log::warn!("could not open {url}: {err}");
            }
        });
        let weak = ui.as_weak();
        ui.on_credentials_edited(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_connect_enabled(valid(&ui));
            }
        });
        let weak = ui.as_weak();
        let sp = spotify.clone();
        ui.on_connect(move || {
            let Some(ui) = weak.upgrade() else { return };
            show_status(&ui, "Waiting for you to approve access in the browser…", false);
            ui.set_connect_enabled(false);
            ui.set_pasted(SharedString::new());
            sp.sign_in(&ui.get_client_id(), &ui.get_client_secret());
            ui.set_paste_visible(sp.signing_in());
        });
        let weak = ui.as_weak();
        let sp = spotify.clone();
        ui.on_finish_paste(move || {
            let Some(ui) = weak.upgrade() else { return };
            let pasted = ui.get_pasted();
            if !pasted.contains("code=") {
                return;
            }
            let (ok, message) = sp.complete_sign_in(&pasted);
            show_status(&ui, if ok { "Finishing sign-in…" } else { &message }, !ok);
        });
        let weak = ui.as_weak();
        ui.on_cancel(move || {
            if let Some(ui) = weak.upgrade() {
                let _ = ui.hide();
            }
        });
        SpotifyDialogCtl { ui, spotify }
    }

    pub fn present(&self) {
        if let Err(err) = self.ui.show() {
            log::warn!("could not show the Spotify dialog: {err}");
        }
    }

    pub fn apply_theme(&self) {
        apply_theme_to(&self.ui.global::<Theme>(), &self.ui.global::<Icons>());
    }

    pub fn on_login(&self, ok: bool, message: &str) {
        if !self.ui.window().is_visible() {
            return;
        }
        if ok {
            self.ui.set_paste_visible(false);
            let _ = self.ui.hide();
        } else {
            show_status(&self.ui, message, true);
            self.ui.set_paste_visible(self.spotify.signing_in());
            self.ui.set_connect_enabled(valid(&self.ui));
        }
    }
}

/// Progress in the secondary colour; errors in full text colour, selectable
/// so the details can be copied.
fn show_status(ui: &SpotifyDialog, text: &str, error: bool) {
    ui.set_status(text.into());
    ui.set_status_error(error);
}

pub struct AboutBox {
    ui: AboutDialog,
}

impl AboutBox {
    pub fn new() -> Self {
        let ui = AboutDialog::new().expect("About dialog");
        apply_theme_to(&ui.global::<Theme>(), &ui.global::<Icons>());
        ui.set_version(VERSION.into());
        let weak = ui.as_weak();
        ui.on_close_window(move || {
            if let Some(ui) = weak.upgrade() {
                let _ = ui.hide();
            }
        });
        AboutBox { ui }
    }

    pub fn show(&self) {
        let _ = self.ui.show();
    }

    pub fn save_snapshot(&self, path: &std::path::Path) {
        crate::window::save_snapshot(self.ui.window(), path);
    }
}

/// Show an error before the app can run, and wait until it is closed.
pub fn fatal(message: &str) {
    let Ok(ui) = AboutDialog::new() else { return };
    apply_theme_to(&ui.global::<Theme>(), &ui.global::<Icons>());
    ui.set_window_title("KEXP".into());
    ui.set_version(VERSION.into());
    ui.set_message(message.into());
    ui.on_close_window(|| {
        let _ = slint::quit_event_loop();
    });
    ui.window().on_close_requested(|| {
        let _ = slint::quit_event_loop();
        slint::CloseRequestResponse::HideWindow
    });
    if ui.show().is_ok() {
        let _ = slint::run_event_loop_until_quit();
    }
}
