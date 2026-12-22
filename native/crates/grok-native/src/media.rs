//! Images returned by ACP and saved in conversation content.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use base64::Engine;
use gpui::{App, Asset, Entity, EntityId, Image, ImageAssetLoader, ImageCacheError, ImageFormat, ImageSource, RenderImage, Window};
use serde_json::Value;

#[derive(Clone, Debug)]
pub enum Media { Path(String), Image(Arc<Image>) }

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PreviewSource {
    Path(PathBuf),
    Inline(Arc<Image>),
}

impl From<PathBuf> for PreviewSource {
    fn from(path: PathBuf) -> Self { Self::Path(path) }
}

type DecodedImage = Result<Arc<RenderImage>, ImageCacheError>;
type ImageBounds = (u32, u32);

#[derive(Clone, Hash)]
struct PreviewRequest {
    scope: EntityId,
    source: PreviewSource,
    bounds: Option<ImageBounds>,
}

struct PreviewAsset;

impl Asset for PreviewAsset {
    type Source = PreviewRequest;
    type Output = DecodedImage;

    fn load(request: PreviewRequest, cx: &mut App) -> impl Future<Output = DecodedImage> + Send + 'static {
        let (decode, is_svg): (Pin<Box<dyn Future<Output = DecodedImage> + Send>>, _) = match request.source {
            PreviewSource::Path(path) => {
                let svg = path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("svg"));
                (Box::pin(ImageAssetLoader::load(path.into(), cx)), svg)
            }
            PreviewSource::Inline(image) => {
                let svg = image.format() == ImageFormat::Svg;
                let renderer = cx.svg_renderer();
                (Box::pin(async move { image.to_image_data(renderer).map_err(Into::into) }), svg)
            }
        };
        async move {
            let decoded = decode.await?;
            // GPUI scales SVGs at rasterization and accounts for that in layout.
            Ok(match request.bounds.filter(|_| !is_svg) {
                Some(bounds) => thumbnail(decoded, bounds),
                None => decoded,
            })
        }
    }
}

fn thumbnail(original: Arc<RenderImage>, bounds: ImageBounds) -> Arc<RenderImage> {
    let dimensions = original.size(0);
    let (width, height) = (dimensions.width.0 as u32, dimensions.height.0 as u32);
    let scale = (bounds.0 as f64 / width as f64).min(bounds.1 as f64 / height as f64);
    if scale >= 1. { return original; }

    let size = ((width as f64 * scale).round().max(1.) as u32, (height as f64 * scale).round().max(1.) as u32);
    let frames: Vec<_> = (0..original.frame_count()).map(|index| {
        let frame = original.size(index);
        let pixels = image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(
            frame.width.0 as u32, frame.height.0 as u32, original.as_bytes(index).unwrap(),
        ).unwrap();
        let resized = image::imageops::resize(&pixels, size.0, size.1, image::imageops::FilterType::Triangle);
        image::Frame::from_parts(resized, 0, 0, original.delay(index))
    }).collect();
    Arc::new(RenderImage::new(frames))
}

#[derive(Default)]
pub(crate) struct PreviewImages {
    entries: HashMap<PreviewSource, (PreviewRequest, Option<Arc<RenderImage>>)>,
}

impl PreviewImages {
    pub(crate) fn original(cache: &Entity<Self>, source: &PreviewSource, window: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
        let scope = cache.entity_id();
        cache.update(cx, |cache, cx| cache.load(scope, source, None, window, cx)).and_then(Result::ok)
    }

    #[cfg(test)]
    pub(crate) fn decoded(&self, source: &PreviewSource) -> Option<&Arc<RenderImage>> {
        self.entries.get(source).and_then(|(_, image)| image.as_ref())
    }

    pub(crate) fn image_source(cache: &Entity<Self>, source: PreviewSource, logical_bounds: Option<(f32, f32)>) -> ImageSource {
        let cache = cache.clone();
        let scope = cache.entity_id();
        ImageSource::from(move |window: &mut Window, cx: &mut App| {
            let scale = window.scale_factor().max(1.);
            let bounds = logical_bounds.map(|(width, height)| ((width * scale).ceil().max(1.) as u32, (height * scale).ceil().max(1.) as u32));
            cache.update(cx, |cache, cx| cache.load(scope, &source, bounds, window, cx))
        })
    }

    fn load(&mut self, scope: EntityId, source: &PreviewSource, mut bounds: Option<ImageBounds>, window: &mut Window, cx: &mut App) -> Option<DecodedImage> {
        if let Some((previous, _)) = self.entries.get(source) {
            // Draft and timeline may display the same image at different sizes.
            // Keep one decode large enough for both.
            if let (Some((width, height)), Some((old_width, old_height))) = (bounds, previous.bounds) {
                bounds = Some((width.max(old_width), height.max(old_height)));
            }
            if bounds != previous.bounds { self.remove(source, window, cx); }
        }
        let (request, decoded) = self.entries.entry(source.clone())
            .or_insert_with(|| (PreviewRequest { scope, source: source.clone(), bounds }, None));
        let result = window.use_asset::<PreviewAsset>(request, cx);
        if let Some(Ok(image)) = &result { *decoded = Some(image.clone()); }
        result
    }

    pub(crate) fn remove(&mut self, source: &PreviewSource, window: &mut Window, cx: &mut App) {
        if let Some(entry) = self.entries.remove(source) { Self::release(entry, window, cx); }
    }

    pub(crate) fn clear(&mut self, window: &mut Window, cx: &mut App) {
        for (_, entry) in self.entries.drain() { Self::release(entry, window, cx); }
    }

    fn release((request, decoded): (PreviewRequest, Option<Arc<RenderImage>>), window: &mut Window, cx: &mut App) {
        cx.remove_asset::<PreviewAsset>(&request);
        if let Some(image) = decoded { cx.drop_image(image, Some(window)); }
    }
}

const MAX_ENCODED: usize = 16 * 1024 * 1024;

pub fn image_extension(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "tif" | "tiff" | "avif"))
}

// Only explicit image references are resolved, never paths found in prose.
// Reject network shares before any filesystem access, including decoded file URLs.
pub fn local_path(raw: &str, roots: &[&Path]) -> Option<String> {
    let raw = raw.trim().trim_matches(|ch| matches!(ch, '"' | '\'' | '<' | '>'));
    let network = |p: &str| p.starts_with(r"\\") || p.starts_with("//");
    if network(raw) || raw.is_empty() { return None; }
    let path = if raw.get(..5).is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:")) {
        let url = url::Url::parse(raw).ok()?;
        if url.host_str().is_some_and(|host| !host.eq_ignore_ascii_case("localhost")) { return None; }
        url.to_file_path().ok()?
    } else {
        if raw.contains("://") || raw.starts_with("data:") { return None; }
        Path::new(raw).to_owned()
    };
    let checked = |path: std::path::PathBuf| {
        let name = path.to_string_lossy();
        (!network(&name) && path.is_absolute() && image_extension(&path) && path.is_file())
            .then(|| path.components().collect::<std::path::PathBuf>().to_string_lossy().into_owned())
    };
    if path.is_absolute() { return checked(path); }
    if path.has_root() || path.components().any(|c| matches!(c, std::path::Component::Prefix(_))) { return None; }
    roots.iter().find_map(|root| checked(root.join(&path)))
}

fn decoded(mime: &str, data: &str) -> Option<Media> {
    if data.is_empty() || data.len() > MAX_ENCODED { return None; }
    let format = ImageFormat::from_mime_type(&mime.trim().to_ascii_lowercase())?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    Some(Media::Image(Arc::new(Image::from_bytes(format, bytes))))
}

pub fn reference(raw: &str, roots: &[&Path]) -> Option<Media> {
    if let Some(data) = raw.strip_prefix("data:") {
        let (meta, payload) = data.split_once(',')?;
        let mut fields = meta.split(';'); let mime = fields.next()?;
        return fields.any(|field| field.eq_ignore_ascii_case("base64")).then(|| decoded(mime, payload)).flatten();
    }
    local_path(raw, roots).map(Media::Path)
}

pub fn extract(value: &Value, roots: &[&Path]) -> Vec<Media> {
    fn walk(value: &Value, depth: usize, roots: &[&Path], out: &mut Vec<Media>) {
        if depth > 8 || out.len() >= 32 { return; }
        if let Some(items) = value.as_array() { for item in items { walk(item, depth + 1, roots, out); } return; }
        let Some(object) = value.as_object() else { return; };
        let raw = |pointer| value.pointer(pointer).and_then(Value::as_str);
        let media = match raw("/type").unwrap_or("") {
            "image" | "image_url" | "input_image" => {
                let data = raw("/data").or_else(|| raw("/source/data"));
                let mime = raw("/mimeType").or_else(|| raw("/mime_type")).or_else(|| raw("/source/media_type")).unwrap_or("image/png");
                data.and_then(|data| decoded(mime, data)).or_else(||
                    ["/image_url/url", "/image_url", "/path", "/url", "/source/path", "/source/url", "/source"].iter()
                        .find_map(|key| raw(key).and_then(|value| reference(value, roots))))
            }
            "resource" | "resource_link" => raw("/resource/blob").zip(raw("/resource/mimeType"))
                .and_then(|(data, mime)| decoded(mime, data)).or_else(|| raw("/uri").or_else(|| raw("/resource/uri")).and_then(|uri| reference(uri, roots))),
            _ => None,
        };
        if let Some(media) = media {
            if !out.iter().any(|old| match (old, &media) { (Media::Image(a), Media::Image(b)) => a.id() == b.id(), (Media::Path(a), Media::Path(b)) => a == b, _ => false }) { out.push(media); }
        }
        for child in object.values().filter(|v| v.is_array() || v.is_object()) { walk(child, depth + 1, roots, out); }
    }
    let mut images = Vec::new(); walk(value, 0, roots, &mut images); images
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extracts_and_deduplicates_embedded_images() {
        let value = serde_json::json!({ "content": [
            { "type": "image", "mimeType": "image/png", "data": "aGVsbG8=" },
            { "type": "image", "mimeType": "image/png", "data": "aGVsbG8=" },
            { "type": "image", "mimeType": "text/plain", "data": "aGVsbG8=" }
        ] });
        let images = extract(&value, &[]);
        assert_eq!(images.len(), 1);
        match &images[0] { Media::Image(image) => assert_eq!(image.bytes, b"hello"), _ => panic!("expected image") }
    }
}
