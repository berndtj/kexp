//! Theme-aware icons, including the tray's four-bar logo.
//!
//! Window icons come from the user's icon theme (Breeze on Plasma). Breeze's
//! SVG icons are drawn in the colour scheme's colours, as KDE's own icon
//! loader does, so they follow light and dark schemes.
//!
//! The tray logo is four vertical bars on a 22 px grid (Plasma's panel icon
//! size): standing still while stopped, moving with the music while playing.
//! It is drawn here, in the panel's text colour read from the Plasma
//! settings, rather than looked up by icon name: a name lookup can return an
//! older icon that Plasma has cached under the same name.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use regex::Regex;

use crate::config::config_home;

pub type Rgb = [u8; 3];

/// The app icon (also installed as kexp-bars in the hicolor theme).
pub const APP_ICON_SVG: &[u8] = include_bytes!("../resources/icons/kexp-bars.svg");

// Tray logo geometry on a 22 px grid; kexp-bars.svg uses the same bars.
const GRID: f32 = 22.0;
const BAR_X: [f32; 4] = [0.0, 6.0, 12.0, 18.0];
const BAR_WIDTH: f32 = 4.0;
const BAR_BOTTOM: f32 = 20.0;
const BAR_MAX: i32 = 18; // tallest bar, in px at 22 px
const BAR_MIN: i32 = 2; // bars never vanish completely
pub const STATIC_HEIGHTS: [i32; 4] = [13, 8, 18, 14];
const RENDER_SIZES: [u32; 6] = [16, 22, 24, 32, 44, 64]; // 44 = 22 px at 2x HiDPI

const DARK_TEXT: Rgb = [0x23, 0x26, 0x29]; // Breeze text colours
const LIGHT_TEXT: Rgb = [0xfc, 0xfc, 0xfc];
const BREEZE_ACCENT: Rgb = [0x3d, 0xae, 0xe9];

// --- KDE settings ----------------------------------------------------------

/// The user's Plasma settings files, each before the defaults its global
/// theme (look-and-feel package) writes to kdedefaults/: a value in the first
/// wins, as with KConfig's cascade. Kubuntu, for one, sets its Plasma style
/// only in kdedefaults/plasmarc.
pub fn plasma_config_files() -> [PathBuf; 4] {
    let (config, defaults) = (config_home(), config_home().join("kdedefaults"));
    [config.join("plasmarc"), defaults.join("plasmarc"), config.join("kdeglobals"), defaults.join("kdeglobals")]
}

/// A value from the first of `paths` that sets it.
fn cascade(paths: &[PathBuf], section: &str, key: &str) -> Option<String> {
    paths.iter().find_map(|p| ini(p, section, key))
}

/// One value from a KDE ini file (case-sensitive keys).
fn ini(path: &Path, section: &str, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut in_section = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_section = line == format!("[{section}]");
        } else if in_section
            && let Some((k, v)) = line.split_once('=')
            && k.trim() == key
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

fn kdeglobals(section: &str, key: &str) -> Option<String> {
    cascade(&plasma_config_files()[2..], section, key)
}

fn rgb(text: &str) -> Option<Rgb> {
    let parts: Vec<u8> = text.split(',').take(3).map(|c| c.trim().parse().ok()).collect::<Option<_>>()?;
    (parts.len() == 3).then(|| [parts[0], parts[1], parts[2]])
}

pub fn hex(color: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", color[0], color[1], color[2])
}

/// The colour scheme's window text colour.
pub fn text_color() -> Rgb {
    kdeglobals("Colors:Window", "ForegroundNormal").and_then(|c| rgb(&c)).unwrap_or(DARK_TEXT)
}

/// The colour scheme's accent (selection) colour.
pub fn accent_color() -> Rgb {
    kdeglobals("Colors:Selection", "BackgroundNormal").and_then(|c| rgb(&c)).unwrap_or(BREEZE_ACCENT)
}

fn window_color() -> Rgb {
    kdeglobals("Colors:Window", "BackgroundNormal").and_then(|c| rgb(&c)).unwrap_or([0xef, 0xf0, 0xf1])
}

/// Best guess at the Plasma panel's text colour.
///
/// A Plasma style with its own colours file ("Breeze Dark", Kubuntu's,
/// third-party) paints the panel in those; the default style follows the
/// colour scheme in kdeglobals.
pub fn panel_text_color() -> Rgb {
    let files = plasma_config_files();
    let style = cascade(&files[..2], "Theme", "name").unwrap_or_else(|| "default".into());
    if style == "default" {
        return text_color();
    }
    let dirs = plasma_style_dirs();
    if let Some(color) = dirs
        .iter()
        .map(|d| d.join(&style).join("colors"))
        .find(|p| p.is_file())
        .and_then(|colors| ini(&colors, "Colors:Window", "ForegroundNormal"))
        .and_then(|c| rgb(&c))
    {
        return color;
    }
    // A style that is not installed where we look: guess from its name.
    if !dirs.iter().any(|d| d.join(&style).is_dir()) && style.to_lowercase().contains("dark") {
        return LIGHT_TEXT;
    }
    text_color()
}

/// Where Plasma styles are installed, the user's own first.
fn plasma_style_dirs() -> Vec<PathBuf> {
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::config::home().join(".local/share"));
    let data_dirs = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty());
    let data_dirs = data_dirs.as_deref().unwrap_or("/usr/local/share:/usr/share");
    std::iter::once(data_home)
        .chain(data_dirs.split(':').filter(|d| !d.is_empty()).map(PathBuf::from))
        .map(|d| d.join("plasma/desktoptheme"))
        .collect()
}

/// The system font's family (Qt's default on Plasma: Noto Sans).
pub fn system_font_family() -> String {
    kdeglobals("General", "font")
        .and_then(|font| font.split(',').next().map(|f| f.trim().to_string()))
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| "Noto Sans".into())
}

/// The system font's size in logical pixels (Qt's default on Plasma: 10 pt).
pub fn system_font_px() -> f32 {
    let points = kdeglobals("General", "font")
        .and_then(|font| font.split(',').nth(1)?.trim().parse::<f32>().ok())
        .filter(|pt| *pt > 0.0)
        .unwrap_or(10.0);
    points * 96.0 / 72.0
}

/// Changes whenever the colour scheme, icon theme or Plasma style changes.
pub fn theme_signature() -> Vec<Option<SystemTime>> {
    plasma_config_files().iter().map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok()).collect()
}

fn icon_theme() -> String {
    kdeglobals("Icons", "Theme").filter(|t| !t.is_empty()).unwrap_or_else(|| "breeze".into())
}

// --- theme icons ------------------------------------------------------------

thread_local! {
    static CACHE: RefCell<HashMap<String, slint::Image>> = RefCell::new(HashMap::new());
}

/// Forget loaded icons, after a theme change.
pub fn clear_cache() {
    CACHE.with(|c| c.borrow_mut().clear());
}

static SCHEME_CLASS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\.ColorScheme-(\w+)\s*\{[^}]*?color\s*:\s*)#[0-9a-fA-F]{3,8}").unwrap());

/// Paint a Breeze SVG in the colour scheme's colours.
fn recolor(svg: &str) -> String {
    let (text, accent, window) = (hex(text_color()), hex(accent_color()), hex(window_color()));
    SCHEME_CLASS
        .replace_all(svg, |caps: &regex::Captures| {
            let color = match &caps[2] {
                "Text" | "ButtonText" | "ViewText" => text.as_str(),
                "Highlight" | "Accent" => accent.as_str(),
                "Background" | "ViewBackground" | "ButtonBackground" => window.as_str(),
                _ => return caps[0].to_string(),
            };
            format!("{}{color}", &caps[1])
        })
        .into_owned()
}

fn find_icon(name: &str) -> Option<PathBuf> {
    let theme = icon_theme();
    [22, 24, 16, 32, 48]
        .iter()
        .find_map(|&size| freedesktop_icons::lookup(name).with_theme(&theme).with_size(size).with_cache().find())
}

/// An icon from the user's icon theme, by name; empty when there is none.
pub fn themed(name: &str) -> slint::Image {
    if let Some(image) = CACHE.with(|c| c.borrow().get(name).cloned()) {
        return image;
    }
    let image = find_icon(name)
        .and_then(|path| {
            if path.extension().is_some_and(|e| e == "svg") {
                let svg = std::fs::read_to_string(&path).ok()?;
                slint::Image::load_from_svg_data(recolor(&svg).as_bytes()).ok()
            } else {
                slint::Image::load_from_path(&path).ok()
            }
        })
        .unwrap_or_default();
    CACHE.with(|c| c.borrow_mut().insert(name.to_string(), image.clone()));
    image
}

/// The first of `names` the theme has.
pub fn themed_any(names: &[&str]) -> slint::Image {
    names.iter().map(|n| themed(n)).find(|i| i.size().width > 0).unwrap_or_default()
}

pub fn app_icon() -> slint::Image {
    slint::Image::load_from_svg_data(APP_ICON_SVG).unwrap_or_default()
}

pub fn volume_icon_name(volume: i32, muted: bool) -> &'static str {
    if muted || volume == 0 {
        "audio-volume-muted"
    } else if volume > 66 {
        "audio-volume-high"
    } else if volume > 33 {
        "audio-volume-medium"
    } else {
        "audio-volume-low"
    }
}

pub fn play_icon_name(playing: bool) -> &'static str {
    if playing { "media-playback-stop" } else { "media-playback-start" }
}

// --- tray logo and menu pixmaps --------------------------------------------

/// 0..1 levels -> whole-pixel bar heights on the 22 px grid.
pub fn levels_to_heights(levels: &[f64; 4]) -> [i32; 4] {
    levels.map(|v| ((BAR_MIN as f64 + v * (BAR_MAX - BAR_MIN) as f64).round() as i32).clamp(BAR_MIN, BAR_MAX))
}

/// The bars at every tray size, as ARGB32 (network byte order) pixmaps.
pub fn bars_pixmaps(heights: [i32; 4], color: Rgb) -> Vec<ksni::Icon> {
    RENDER_SIZES
        .iter()
        .map(|&size| {
            let scale = size as f32 / GRID;
            let mut data = vec![0u8; (size * size * 4) as usize];
            for (x, h) in BAR_X.iter().zip(heights) {
                // Pixel coverage of the bar, so odd sizes stay crisp-edged.
                let (x0, x1) = (x * scale, (x + BAR_WIDTH) * scale);
                let (y0, y1) = ((BAR_BOTTOM - h as f32) * scale, BAR_BOTTOM * scale);
                for py in 0..size {
                    let cy = (y1.min(py as f32 + 1.0) - y0.max(py as f32)).clamp(0.0, 1.0);
                    if cy == 0.0 {
                        continue;
                    }
                    for px in 0..size {
                        let cx = (x1.min(px as f32 + 1.0) - x0.max(px as f32)).clamp(0.0, 1.0);
                        let alpha = (cx * cy * 255.0).round() as u8;
                        if alpha > 0 {
                            let i = ((py * size + px) * 4) as usize;
                            data[i..i + 4].copy_from_slice(&[alpha, color[0], color[1], color[2]]);
                        }
                    }
                }
            }
            ksni::Icon { width: size as i32, height: size as i32, data }
        })
        .collect()
}

/// A filled heart in `color`, as PNG (for the tray menu).
pub fn heart_png(color: Rgb, size: u32) -> Vec<u8> {
    use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};
    let Some(mut pixmap) = Pixmap::new(size, size) else { return Vec::new() };
    let s = size as f32 / 24.0; // drawn on a 24 px grid
    let mut pb = PathBuilder::new();
    pb.move_to(12.0 * s, 20.5 * s);
    pb.cubic_to(5.0 * s, 15.5 * s, 2.0 * s, 12.0 * s, 2.0 * s, 8.25 * s);
    pb.cubic_to(2.0 * s, 5.4 * s, 4.3 * s, 3.5 * s, 6.9 * s, 3.5 * s);
    pb.cubic_to(9.1 * s, 3.5 * s, 10.9 * s, 4.7 * s, 12.0 * s, 6.5 * s);
    pb.cubic_to(13.1 * s, 4.7 * s, 14.9 * s, 3.5 * s, 17.1 * s, 3.5 * s);
    pb.cubic_to(19.7 * s, 3.5 * s, 22.0 * s, 5.4 * s, 22.0 * s, 8.25 * s);
    pb.cubic_to(22.0 * s, 12.0 * s, 19.0 * s, 15.5 * s, 12.0 * s, 20.5 * s);
    pb.close();
    let Some(path) = pb.finish() else { return Vec::new() };
    let mut paint = Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], 255);
    paint.anti_alias = true;
    pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    pixmap.encode_png().unwrap_or_default()
}

/// Album art scaled down to a menu icon, as PNG.
pub fn artwork_png(path: &Path) -> Option<Vec<u8>> {
    let image = image::open(path).ok()?.thumbnail(64, 64);
    let mut png = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heights_are_clamped() {
        assert_eq!(levels_to_heights(&[0.0, 0.5, 1.0, 2.0]), [2, 10, 18, 18]);
    }

    #[test]
    fn bars_fill_their_columns() {
        let icons = bars_pixmaps(STATIC_HEIGHTS, [255, 0, 0]);
        let icon = icons.iter().find(|i| i.width == 22).unwrap();
        let alpha = |x: usize, y: usize| icon.data[(y * 22 + x) * 4];
        assert_eq!(alpha(1, 19), 255); // inside bar 1
        assert_eq!(alpha(4, 19), 0); // the gap
        assert_eq!(alpha(13, 2), 255); // top of the tallest bar
        assert_eq!(alpha(1, 6), 0); // above bar 1 (13 px tall)
    }

    #[test]
    fn recolors_breeze_stylesheets() {
        let svg = ".ColorScheme-Text { color:#232629; } .ColorScheme-NegativeText { color:#da4453; }";
        let out = recolor(svg);
        assert!(out.contains(&hex(text_color())) && out.contains("#da4453"));
    }
}
