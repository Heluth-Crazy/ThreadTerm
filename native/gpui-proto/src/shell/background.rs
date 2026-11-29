use super::*;
use anyhow::Context as _;
use image::{Frame, ImageReader, Rgba, RgbaImage, imageops};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, PartialEq)]
struct Request {
    folder: PathBuf,
    layer: Layer,
    size: Size<Pixels>,
    base: Hsla,
    sidebar: Hsla,
    text: Hsla,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Layer {
    image: String,
    opacity: f32,
    overlay: f32,
    blur: f32,
    fit: Fit,
    focus_x: f32,
    focus_y: f32,
    scale: f32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Fit {
    Cover,
    Contain,
    Tile,
}

#[derive(Clone)]
pub(super) struct Picture {
    window: Arc<RenderImage>,
    frost: Arc<RenderImage>,
    size: Size<Pixels>,
}

#[derive(Default)]
pub(super) struct State {
    wanted: Option<Request>,
    ready: Option<(Request, Option<Picture>)>,
    loading: bool,
}

impl State {
    pub(super) fn resolve(
        &mut self,
        settings: &threadterm_client::protocol::Settings,
        p: Palette,
        size: Size<Pixels>,
        cx: &mut Context<Shell>,
    ) -> Option<Picture> {
        let wanted = Request::resolve(settings, p, size);
        if wanted != self.wanted && std::env::var_os("THREADTERM_GPUI_DEBUG").is_some() {
            eprintln!("shell picture request: active={} size={size:?}", wanted.is_some());
        }
        self.wanted = wanted;
        let Some(wanted) = self.wanted.as_ref() else {
            self.ready = None;
            return None;
        };
        if let Some((_, picture)) = self.ready.as_ref().filter(|(key, _)| key == wanted) {
            return picture.clone();
        }
        if !self.loading {
            self.loading = true;
            let request = wanted.clone();
            let worker_request = request.clone();
            let task = cx
                .background_executor()
                .spawn(async move { worker_request.render() });
            cx.spawn(async move |shell, cx| {
                let result = task.await;
                if std::env::var_os("THREADTERM_GPUI_DEBUG").is_some() {
                    match &result {
                        Ok(_) => eprintln!("shell picture raster ready: {:?}", request.size),
                        Err(error) => eprintln!("shell picture fallback: {error:#}"),
                    }
                }
                let _ = shell.update(cx, |shell, cx| {
                    let state = &mut shell.background;
                    state.loading = false;
                    if state.wanted.as_ref() == Some(&request) {
                        state.ready = Some((request, result.ok()));
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        // Keep the same picture during a live resize until the new raster is ready.
        self.ready.as_ref().and_then(|(key, picture)| {
            (key.layer == wanted.layer && key.base == wanted.base && key.sidebar == wanted.sidebar)
                .then(|| picture.clone())
                .flatten()
        })
    }
}

impl Request {
    fn resolve(
        settings: &threadterm_client::protocol::Settings,
        p: Palette,
        size: Size<Pixels>,
    ) -> Option<Self> {
        let name = settings
            .extra
            .get("themeSelection")?
            .as_str()?
            .strip_prefix("custom:")?;
        let json = settings
            .extra
            .get("customThemes")?
            .get(name)?
            .get("backgrounds")?
            .get("window")?;
        let mut layer: Layer = serde_json::from_value(json.clone()).ok()?;
        if !valid_id(&layer.image) {
            return None;
        }
        layer.opacity = layer.opacity.clamp(0., 100.);
        layer.overlay = layer.overlay.clamp(0., 100.);
        layer.blur = layer.blur.clamp(0., 100.);
        layer.focus_x = layer.focus_x.clamp(0., 100.);
        layer.focus_y = layer.focus_y.clamp(0., 100.);
        layer.scale = layer.scale.clamp(50., 200.);
        let profile = std::env::var_os("THREADTERM_V3_USER_DATA")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("APPDATA").map(|appdata| PathBuf::from(appdata).join("ThreadTerm"))
            })?;
        Some(Self {
            folder: profile.join("backgrounds"),
            layer,
            size,
            base: p.bg,
            sidebar: p.sidebar,
            text: p.text,
        })
    }

    fn render(&self) -> anyhow::Result<Picture> {
        if !in_manifest(&self.folder, &self.layer.image) {
            anyhow::bail!("The picture is absent from the local manifest");
        }
        let path = self.folder.join(format!("{}.webp", self.layer.image));
        let metadata = std::fs::metadata(&path).context("Reading picture metadata")?;
        if metadata.len() > 32 * 1024 * 1024 {
            anyhow::bail!("The picture exceeds the stored size limit");
        }
        let mut reader = ImageReader::open(path)
            .context("Opening the picture")?
            .with_guessed_format()
            .context("Reading the picture format")?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(128 * 1024 * 1024);
        reader.limits(limits);
        let original = reader.decode().context("Decoding the picture")?.into_rgba8();
        let width = f32::from(self.size.width).max(1.);
        let height = f32::from(self.size.height).max(1.);
        let sample = (1440. / width.max(height)).min(1.);
        let (w, h) = (
            (width * sample).round().max(1.) as u32,
            (height * sample).round().max(1.) as u32,
        );
        let mut backdrop = render_layer(&original, w, h, sample, &self.layer, rgb8(self.base));
        if self.layer.blur > 0. {
            backdrop = imageops::fast_blur(&backdrop, self.layer.blur * sample);
        }

        // As in the web shell, inherited navigation uses its own single tint.
        let mut frosted = imageops::fast_blur(&backdrop, 24. * sample);
        let sidebar = rgb8(self.sidebar);
        for pixel in frosted.pixels_mut() {
            let [r, g, b, _] = pixel.0.map(f32::from);
            let gray = 0.213 * r + 0.715 * g + 0.072 * b;
            for (channel, &tint) in pixel.0.iter_mut().take(3).zip(&sidebar.0) {
                let saturated = (gray + 1.6 * (f32::from(*channel) - gray)).clamp(0., 255.);
                *channel = (0.72 * f32::from(tint) + 0.28 * saturated).round() as u8;
            }
        }

        let base = rgb8(self.base);
        let ink = luminance(rgb8(self.text));
        let extremes = backdrop.pixels().fold((255, 0), |(low, high), pixel| {
            let low = low.min(pixel.0.iter().take(3).copied().min().unwrap_or(low));
            let high = high.max(pixel.0.iter().take(3).copied().max().unwrap_or(high));
            (low, high)
        });
        let worst = if ink < 0.5 { extremes.0 } else { extremes.1 };
        let mut overlay = self.layer.overlay / 100.;
        while overlay < 1.
            && contrast(
                ink,
                luminance(blend(Rgba([worst, worst, worst, 255]), base, overlay)),
            ) < 4.5
        {
            overlay = (overlay + 0.025).min(1.);
        }
        if overlay > 0. {
            for pixel in backdrop.pixels_mut() {
                *pixel = blend(*pixel, base, overlay);
            }
        }
        Ok(Picture {
            window: to_render_image(backdrop),
            frost: to_render_image(frosted),
            size: self.size,
        })
    }
}

impl Picture {
    pub(super) fn window(&self) -> impl IntoElement {
        self.paint(false, Pixels::ZERO)
    }

    pub(super) fn frost(&self, corner_radius: Pixels) -> impl IntoElement {
        self.paint(true, corner_radius)
    }

    fn paint(&self, frosted: bool, corner_radius: Pixels) -> impl IntoElement {
        let image = if frosted {
            self.frost.clone()
        } else {
            self.window.clone()
        };
        let size = self.size;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let screen = Bounds::new(Point::default(), size);
                let _ = window.paint_image(
                    bounds,
                    screen,
                    Corners::all(corner_radius),
                    image.clone(),
                    0,
                    false,
                );
            },
        )
        .absolute()
        .inset_0()
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}

fn in_manifest(folder: &Path, id: &str) -> bool {
    let read = || -> Option<bool> {
        let data = std::fs::read(folder.join("manifest.json")).ok()?;
        let manifest: serde_json::Value = serde_json::from_slice(&data).ok()?;
        let listed = manifest.get("version")?.as_u64()? == 1
            && manifest
                .get("images")?
                .as_array()?
                .iter()
                .any(|record| record.get("id").and_then(serde_json::Value::as_str) == Some(id));
        Some(listed)
    };
    read().unwrap_or(false)
}

fn render_layer(
    image: &RgbaImage,
    w: u32,
    h: u32,
    sample: f32,
    layer: &Layer,
    base: Rgba<u8>,
) -> RgbaImage {
    let (iw, ih) = (image.width() as f32, image.height() as f32);
    let (rx, ry) = (w as f32 / iw, h as f32 / ih);
    let scale = layer.scale / 100.
        * match layer.fit {
            Fit::Cover => rx.max(ry),
            Fit::Contain => rx.min(ry),
            Fit::Tile => 320. * sample / iw,
        };
    let (width, height) = (
        (iw * scale).round().max(1.) as u32,
        (ih * scale).round().max(1.) as u32,
    );
    let mut result = RgbaImage::from_pixel(w, h, base);
    // Clip the resize before allocation when a panoramic photo covers a tall screen.
    let (start_x, start_y) = if layer.fit == Fit::Tile {
        (0, 0)
    } else {
        (
            ((w as f32 - width as f32) * layer.focus_x / 100.).round() as i64,
            ((h as f32 - height as f32) * layer.focus_y / 100.).round() as i64,
        )
    };
    for (x, y, out) in result.enumerate_pixels_mut() {
        let (x, y) = (i64::from(x) - start_x, i64::from(y) - start_y);
        let (x, y) = if layer.fit == Fit::Tile {
            (x % i64::from(width), y % i64::from(height))
        } else if x < 0 || y < 0 || x >= i64::from(width) || y >= i64::from(height) {
            continue;
        } else {
            (x, y)
        };
        let src_x = (((x as f32 + 0.5) * iw / width as f32) - 0.5).clamp(0., iw - 1.);
        let src_y = (((y as f32 + 0.5) * ih / height as f32) - 0.5).clamp(0., ih - 1.);
        let pixel = image::imageops::interpolate_bilinear(image, src_x, src_y).unwrap_or(base);
        *out = blend(
            base,
            pixel,
            f32::from(pixel.0[3]) / 255. * layer.opacity / 100.,
        );
    }
    result
}

fn rgb8(color: Hsla) -> Rgba<u8> {
    let color = color.to_rgb();
    Rgba([
        (255. * color.r).round() as u8,
        (255. * color.g).round() as u8,
        (255. * color.b).round() as u8,
        255,
    ])
}

fn blend(bottom: Rgba<u8>, top: Rgba<u8>, alpha: f32) -> Rgba<u8> {
    let mut out = bottom;
    for channel in 0..3 {
        out.0[channel] = (f32::from(bottom.0[channel]) * (1. - alpha)
            + f32::from(top.0[channel]) * alpha)
            .round() as u8;
    }
    out
}

fn luminance(pixel: Rgba<u8>) -> f32 {
    let linear = |channel: u8| {
        let channel = f32::from(channel) / 255.;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(pixel.0[0]) + 0.7152 * linear(pixel.0[1]) + 0.0722 * linear(pixel.0[2])
}

fn contrast(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn to_render_image(mut image: RgbaImage) -> Arc<RenderImage> {
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new([Frame::new(image)]))
}

#[cfg(test)]
mod tests {
    use super::{Fit, Layer, render_layer, valid_id};
    use image::{Rgba, RgbaImage};

    #[test]
    fn picture_lookup_accepts_only_content_hash_names() {
        assert!(valid_id(&"abcdef12".repeat(8)));
        assert!(!valid_id(&"ABCDEF12".repeat(8)));
        assert!(!valid_id(&format!("../{}", "a".repeat(61))));
    }

    #[test]
    fn contain_places_the_picture_on_its_focus_edge() {
        let input = RgbaImage::from_pixel(4, 2, Rgba([255, 0, 0, 255]));
        let base = Rgba([0, 0, 0, 255]);
        let layer = Layer {
            image: String::new(),
            opacity: 100.,
            overlay: 0.,
            blur: 0.,
            fit: Fit::Contain,
            focus_x: 50.,
            focus_y: 100.,
            scale: 100.,
        };
        let image = render_layer(&input, 4, 4, 1., &layer, base);
        assert_eq!(image.get_pixel(0, 0), &base);
        assert_eq!(image.get_pixel(0, 2), input.get_pixel(0, 0));
    }
}
