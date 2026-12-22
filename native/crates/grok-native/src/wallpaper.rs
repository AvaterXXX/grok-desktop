//! Bundled native wallpapers and theme gradients, rendered by GPUI.
use std::sync::{Arc, Mutex, OnceLock};
use gpui::{div, prelude::*, AnyElement, Image, ImageFormat};
use crate::media::PreviewSource;

pub const PRESETS: [(&str, &str); 6] = [
    ("alpine-lake", "wallpaper.lake"),
    ("sand-dunes", "wallpaper.dunes"),
    ("misty-coast", "wallpaper.coast"),
    ("grok-eclipse", "wallpaper.grok"),
    ("x-graphite", "wallpaper.x"),
    ("spacex-horizon", "wallpaper.spacex"),
];

pub fn preset(id: &str, thumb: bool) -> Option<Arc<Image>> {
    static IMAGES: OnceLock<Mutex<std::collections::HashMap<(String, bool), Arc<Image>>>> = OnceLock::new();
    let mut images = IMAGES.get_or_init(Default::default).lock().ok()?;
    let key = (id.to_string(), thumb);
    if let Some(image) = images.get(&key) { return Some(image.clone()); }
    let bytes: &[u8] = match (id, thumb) {
        ("alpine-lake", false) => include_bytes!("../resources/wallpapers/alpine-lake.jpg"),
        ("alpine-lake", true) => include_bytes!("../resources/wallpapers/alpine-lake-thumb.jpg"),
        ("sand-dunes", false) => include_bytes!("../resources/wallpapers/sand-dunes.jpg"),
        ("sand-dunes", true) => include_bytes!("../resources/wallpapers/sand-dunes-thumb.jpg"),
        ("misty-coast", false) => include_bytes!("../resources/wallpapers/misty-coast.jpg"),
        ("misty-coast", true) => include_bytes!("../resources/wallpapers/misty-coast-thumb.jpg"),
        ("grok-eclipse", false) => include_bytes!("../resources/wallpapers/grok-eclipse.jpg"),
        ("grok-eclipse", true) => include_bytes!("../resources/wallpapers/grok-eclipse-thumb.jpg"),
        ("x-graphite", false) => include_bytes!("../resources/wallpapers/x-graphite.jpg"),
        ("x-graphite", true) => include_bytes!("../resources/wallpapers/x-graphite-thumb.jpg"),
        ("spacex-horizon", false) => include_bytes!("../resources/wallpapers/spacex-horizon.jpg"),
        ("spacex-horizon", true) => include_bytes!("../resources/wallpapers/spacex-horizon-thumb.jpg"),
        _ => return None,
    };
    let image = Arc::new(Image::from_bytes(ImageFormat::Jpeg, bytes.to_vec()));
    images.insert(key, image.clone()); Some(image)
}

fn gradient(kind: &str, dark: bool) -> Option<(f32, f32, [u32; 3])> {
    Some(match (kind, dark) {
        ("aurora", true) => (145., 0.4, [0x1a1030, 0x0f172a, 0x134e4a]),
        ("ember", true) => (160., 0.45, [0x1c1010, 0x3b1d1d, 0x1a1020]),
        ("ocean", true) => (150., 0.5, [0x0b1220, 0x0e2a4a, 0x0f172a]),
        ("mist", true) => (180., 0.5, [0x18181b, 0x27272a, 0x1e1b2e]),
        ("aurora", false) => (145., 0.45, [0xede9fe, 0xe0f2fe, 0xccfbf1]),
        ("ember", false) => (160., 0.5, [0xfff1f2, 0xffedd5, 0xfafafa]),
        ("ocean", false) => (150., 0.5, [0xeff6ff, 0xdbeafe, 0xf8fafc]),
        ("mist", false) => (180., 0.55, [0xf4f4f5, 0xe4e4e7, 0xfafafa]),
        _ => return None,
    })
}

pub fn swatch(kind: &str, dark: bool) -> Option<gpui::Background> {
    let (angle, first, last) = match (kind, dark) {
        ("aurora", true) => (145., 0x1a1030, 0x134e4a), ("ember", true) => (160., 0x1c1010, 0x3b1d1d),
        ("ocean", true) => (150., 0x0b1220, 0x0e2a4a), ("mist", true) => (180., 0x18181b, 0x1e1b2e),
        ("aurora", false) => (145., 0xddd6fe, 0x99f6e4), ("ember", false) => (160., 0xfecaca, 0xfdba74),
        ("ocean", false) => (150., 0xbfdbfe, 0x7dd3fc), ("mist", false) => (180., 0xe4e4e7, 0xa1a1aa),
        _ => return None,
    };
    Some(gpui::linear_gradient(angle, gpui::linear_color_stop(gpui::rgb(first), 0.), gpui::linear_color_stop(gpui::rgb(last), 1.)))
}

pub fn contains(kind: &str) -> bool {
    PRESETS.iter().any(|(id, _)| *id == kind) || gradient(kind, false).is_some()
}

/// Classify the decoded photo once, using a small grid in its visible center.
pub fn prefers_dark(image: &gpui::RenderImage) -> bool {
    let size = image.size(0);
    let bytes = image.as_bytes(0).unwrap_or_default();
    let width = size.width.0 as usize;
    let height = size.height.0 as usize;
    let mut total = 0.;
    for row in 1..=9 {
        for col in 1..=9 {
            let pixel = ((row * height / 10) * width + (col * width / 10)) * 4;
            let Some(bgra) = bytes.get(pixel..pixel + 4) else { return false; };
            let light = 0.2126 * bgra[2] as f32 + 0.7152 * bgra[1] as f32 + 0.0722 * bgra[0] as f32;
            let alpha = bgra[3] as f32 / 255.;
            total += light * alpha + 145. * (1. - alpha);
        }
    }
    total / 81. < 145.
}

pub fn gradient_layer(kind: &str, dark: bool) -> Option<AnyElement> {
    let (angle, mid, [first, middle, last]) = gradient(kind, dark)?;
    let gradient = |from: gpui::Hsla, from_at, to: gpui::Hsla, to_at| gpui::linear_gradient(angle,
        gpui::linear_color_stop(from, from_at), gpui::linear_color_stop(to, to_at));
    let middle: gpui::Hsla = gpui::rgb(middle).into();
    // Two gradients preserve the middle stop without allocating a window-sized bitmap.
    Some(div().relative().size_full().bg(gradient(gpui::rgb(first).into(), 0., middle, mid))
        .child(div().absolute().inset_0().bg(gradient(middle.opacity(0.), mid, gpui::rgb(last).into(), 1.)))
        .into_any_element())
}

pub fn custom(data_url: &str, path: &str) -> Option<PreviewSource> {
    if let Some((head, encoded)) = data_url.split_once(',') {
        use base64::Engine;
        let mime = head.strip_prefix("data:")?.strip_suffix(";base64")?;
        let format = ImageFormat::from_mime_type(mime)?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
        return Some(PreviewSource::Inline(Arc::new(Image::from_bytes(format, bytes))));
    }
    (!path.is_empty()).then(|| std::path::PathBuf::from(path).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gradients_keep_original_stops_and_custom_data_is_decoded_locally() {
        assert_eq!(gradient("aurora", false), Some((145., 0.45, [0xede9fe, 0xe0f2fe, 0xccfbf1])));
        assert!(custom("data:image/png;base64,aGVsbG8=", "").is_some());
        assert!(custom("data:image/png;base64,!", "").is_none());
        for (id, _) in PRESETS {
            assert!(preset(id, true).is_some() && preset(id, false).is_some());
        }
        assert!(preset("rocket", true).is_none());
    }
}
