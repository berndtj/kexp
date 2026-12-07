//! Desktop notifications through the freedesktop notification service.
//!
//! Notifications carry artwork, replace the previous one with the same tag,
//! and link to our .desktop file, which Plasma uses for the app name, icon
//! and per-app notification settings.
//!
//! Replacing only happens while the previous popup is still on screen.
//! Plasma keeps a replaced notification's "expired" state, so replacing one
//! that has already timed out into the history would update it silently,
//! with no popup.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use notify_rust::{Hint, Notification, Timeout};

use crate::{APP_ID, APP_NAME, ICON_NAME, app, rt};

/// What pressing a notification button does.
#[derive(Clone, Debug)]
pub enum NotifyAction {
    SaveTrack(crate::tracks::Track),
}

pub struct Note {
    pub title: String,
    pub lines: Vec<String>,
    pub image: Option<PathBuf>,
    pub tag: &'static str,
    pub timeout_ms: u32,
    /// (action name, button label), and what pressing it does.
    pub action: Option<(&'static str, &'static str, NotifyAction)>,
}

impl Note {
    pub fn new(title: impl Into<String>, lines: Vec<String>) -> Self {
        Note { title: title.into(), lines, image: None, tag: "status", timeout_ms: 6000, action: None }
    }
}

/// The body supports simple markup, so escape API text ("Simon & Garfunkel").
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[derive(Default)]
pub struct Notifier {
    /// tag -> (notification id, time it stops showing) while on screen.
    showing: HashMap<&'static str, (u32, Instant)>,
    /// tag -> generation of its latest notification (older button presses are stale).
    generation: HashMap<&'static str, u64>,
}

impl Notifier {
    pub fn notify(&mut self, note: Note) {
        let lines: Vec<String> = note.lines.into_iter().filter(|l| !l.is_empty()).collect();
        let replace = self.showing_id(note.tag);
        let generation = self.generation.entry(note.tag).or_default();
        *generation += 1;
        let (tag, generation, timeout_ms) = (note.tag, *generation, note.timeout_ms);

        let mut n = Notification::new();
        n.appname(APP_NAME)
            .summary(&note.title)
            .body(&lines.iter().map(|l| escape(l)).collect::<Vec<_>>().join("\n"))
            .icon(ICON_NAME)
            .hint(Hint::DesktopEntry(APP_ID.into()))
            .timeout(Timeout::Milliseconds(timeout_ms));
        if let Some(image) = &note.image {
            n.hint(Hint::ImagePath(image.to_string_lossy().into_owned()));
        }
        if let Some(id) = replace {
            n.id(id);
        }
        let action = note.action.map(|(name, label, what)| {
            n.action(name, label);
            (name, what)
        });

        // Sending and waiting for a button press block, so they run on a thread.
        let spawned = std::thread::Builder::new().name("kexp-notify".into()).spawn(move || {
            let handle = match n.show() {
                Ok(handle) => handle,
                Err(err) => {
                    log::warn!("notification failed: {err}");
                    return;
                }
            };
            let id = handle.id();
            rt::on_ui_thread(move || app::call(|a| a.notifier.borrow_mut().shown(tag, id, timeout_ms)));
            handle.wait_for_action(move |pressed| {
                let pressed = pressed.to_string();
                rt::on_ui_thread(move || {
                    app::call(|a| {
                        let current = a.notifier.borrow_mut().closed(tag, id, generation);
                        if current
                            && let Some((name, what)) = action
                            && pressed == name
                        {
                            a.notify_action(what);
                        }
                    })
                });
            });
        });
        if let Err(err) = spawned {
            log::warn!("notification thread: {err}");
        }
    }

    fn shown(&mut self, tag: &'static str, id: u32, timeout_ms: u32) {
        self.showing.insert(tag, (id, Instant::now() + Duration::from_millis(timeout_ms as u64)));
    }

    /// A popup was acted on or went away. Returns whether it is the tag's
    /// latest notification.
    fn closed(&mut self, tag: &'static str, id: u32, generation: u64) -> bool {
        let current = self.generation.get(tag) == Some(&generation);
        if current && self.showing.get(tag).is_some_and(|(shown, _)| *shown == id) {
            self.showing.remove(tag);
        }
        current
    }

    /// The id of this tag's notification if its popup is still visible.
    fn showing_id(&mut self, tag: &'static str) -> Option<u32> {
        let (id, until) = *self.showing.get(tag)?;
        if Instant::now() + Duration::from_millis(500) >= until {
            // Timed out (backup for the closed signal).
            self.showing.remove(tag);
            return None;
        }
        Some(id)
    }
}
