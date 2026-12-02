use std::{io::Cursor, sync::Arc};

use gpui_kit::{
    base::{InlineElement, MarkdownNode, text::ImageNode},
    *,
};
use threadterm_mac as mac;
use url::Url;

pub(super) const NODE: &str = "chat-picture";
const MAX_BYTES: usize = 5 * 1024 * 1024;
const MAX_DATA_URL: usize = MAX_BYTES.div_ceil(3) * 4 + 128;
const MAX_SVG_BYTES: usize = 512 * 1024;
const MAX_DIMENSION: u32 = 4096;
const DISPLAY_WIDTH: u32 = 400;
const DISPLAY_HEIGHT: u32 = 320;

#[derive(Clone, PartialEq, Eq, Debug)]
enum Source {
    Data(SharedString),
    Remote(Url),
    Unavailable,
}

#[derive(Clone)]
struct Picture {
    source: Source,
    alt: SharedString,
}

impl Source {
    fn from_href(href: &str) -> Self {
        let href = href.trim();
        if href
            .get(..5)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
        {
            return if href.len() <= MAX_DATA_URL {
                Self::Data(href.to_owned().into())
            } else {
                Self::Unavailable
            };
        }
        if !href
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http:/"))
            && !href
                .get(..7)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https:/"))
            && !href.starts_with("//")
        {
            return Self::Unavailable;
        }
        let absolute = href.starts_with("//").then(|| format!("https:{href}"));
        match Url::parse(absolute.as_deref().unwrap_or(href)) {
            Ok(mut url)
                if matches!(url.scheme(), "http" | "https")
                    && url.host_str().is_some()
                    && url.username().is_empty()
                    && url.password().is_none() =>
            {
                url.set_fragment(None);
                Self::Remote(url)
            }
            _ => Self::Unavailable,
        }
    }
}

pub(super) fn parse(node: &ImageNode) -> MarkdownNode {
    let picture = Picture {
        source: Source::from_href(&node.url),
        alt: node.alt.clone().unwrap_or_default(),
    };
    MarkdownNode::new(NODE, picture.clone())
        .text(picture.alt.clone())
        .accessibility_label(picture.alt)
}

#[derive(Clone)]
enum Loading {
    Inert,
    Pending,
    Ready(Arc<RenderImage>),
    Failed,
}

struct PictureState {
    source: Source,
    loading: Loading,
}

pub(super) fn render(
    node: &MarkdownNode,
    tokens: mac::Tokens,
    zh: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<InlineElement> {
    let picture = node.data::<Picture>()?;
    let typography = mac::Typography::current(cx);
    let state = window.use_keyed_state("picture", cx, |_, _| PictureState {
        source: picture.source.clone(),
        loading: Loading::Inert,
    });
    if state.read(cx).source != picture.source {
        state.update(cx, |state, _| {
            state.source = picture.source.clone();
            state.loading = Loading::Inert;
        });
    }
    if matches!(
        (&picture.source, &state.read(cx).loading),
        (Source::Data(_), Loading::Inert)
    ) {
        load(&state, window, cx);
    }
    let alt: SharedString = if picture.alt.trim().is_empty() {
        if zh { "图片" } else { "Image" }.into()
    } else {
        picture.alt.clone()
    };
    let host = match &picture.source {
        Source::Remote(url) => url.host_str(),
        _ => None,
    };
    let label = if let Some(host) = host {
        format!("{alt} · {host}").into()
    } else {
        alt.clone()
    };
    let placeholder = || {
        let caption = label.clone();
        mac::markdown_image(tokens).max_w(px(340.)).flex_wrap()
            .font(crate::ui_font()).text_size(px(12.)).line_height(px(18.)).child(
            super::super::secondary_text(div().id("picture-caption").min_w_0().max_w_full(), &typography)
                .text_color(tokens.muted)
                .tooltip(move |_, cx| mac::tip(caption.clone(), tokens, cx))
                .child(label),
        )
    };
    let loading = state.read(cx).loading.clone();
    Some(InlineElement::new(match loading {
        Loading::Ready(image) => {
            let size = image.size(0);
            div()
                .id("loaded")
                .role(Role::Image)
                .aria_label(alt)
                .child(
                    img(image)
                        .w(px(size.width.0 as f32))
                        .h(px(size.height.0 as f32))
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element()
        }
        Loading::Pending => placeholder()
            .child(if zh { "载入中…" } else { "Loading…" })
            .into_any_element(),
        Loading::Failed => placeholder()
            .child(if zh { "载入失败" } else { "Couldn't load" })
            .into_any_element(),
        Loading::Inert => {
            if matches!(picture.source, Source::Remote(_)) {
                let action = if zh { "载入图片" } else { "Load image" };
                placeholder()
                    .child(
                        mac::button("load", action, tokens, mac::ButtonKind::Default).on_click(
                            move |_, window, cx| {
                                cx.stop_propagation();
                                load(&state, window, cx);
                            },
                        ),
                    )
                    .into_any_element()
            } else {
                placeholder().into_any_element()
            }
        }
    }))
}

fn load(state: &Entity<PictureState>, window: &Window, cx: &mut App) {
    let source = state.read(cx).source.clone();
    if !matches!(state.read(cx).loading, Loading::Inert) {
        return;
    }
    state.update(cx, |state, _| state.loading = Loading::Pending);
    let weak = state.downgrade();
    let decode = source.clone();
    let task = cx.background_executor().spawn(async move {
        match decode {
            Source::Data(url) => decode_data(&url),
            Source::Remote(url) => {
                fetch(&url).and_then(|bytes| decode_raster(&bytes).or_else(|| decode_svg(&bytes)))
            }
            Source::Unavailable => None,
        }
    });
    window
        .spawn(cx, async move |cx| {
            let image = task.await;
            _ = weak.update(cx, |state, cx| {
                if state.source == source {
                    state.loading = image.map_or(Loading::Failed, Loading::Ready);
                    cx.notify();
                }
            });
        })
        .detach();
}

pub(in crate::chat) fn decode_data(url: &str) -> Option<Arc<RenderImage>> {
    if url.len() > MAX_DATA_URL {
        return None;
    }
    let data = data_url::DataUrl::process(url).ok()?;
    let mime = data.mime_type();
    if mime.type_ != "image" {
        return None;
    }
    let format = match mime.subtype.as_str() {
        "x-icon" | "vnd.microsoft.icon" => ImageFormat::Ico,
        _ => ImageFormat::from_mime_type(&format!("image/{}", mime.subtype))?,
    };
    let (bytes, _) = data.decode_to_vec().ok()?;
    match format {
        ImageFormat::Svg => decode_svg(&bytes),
        _ => decode_raster(&bytes),
    }
}

fn decode_raster(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let mut rgba = if image.width() > DISPLAY_WIDTH || image.height() > DISPLAY_HEIGHT {
        image.thumbnail(DISPLAY_WIDTH, DISPLAY_HEIGHT).into_rgba8()
    } else {
        image.into_rgba8()
    };
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(rgba)])))
}

fn decode_svg(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    use resvg::{tiny_skia, usvg};

    if bytes.len() > MAX_SVG_BYTES {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    if !text
        .trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with('<')
    {
        return None;
    }
    let options = usvg::Options {
        // SVGs inherit the outer picture's consent. Nested resources never read
        // local files or introduce a second decoder or an unbounded image.
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            resolve_data: Box::new(|_, _, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(text, &options).ok()?;
    let (width, height) = (tree.size().width(), tree.size().height());
    if width > MAX_DIMENSION as f32 || height > MAX_DIMENSION as f32 {
        return None;
    }
    let scale = (DISPLAY_WIDTH as f32 / width)
        .min(DISPLAY_HEIGHT as f32 / height)
        .min(1.);
    let width = (width * scale).ceil() as u32;
    let height = (height * scale).ceil() as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut pixels = pixmap.take();
    for pixel in pixels.chunks_exact_mut(4) {
        swap_rgba_pa_to_bgra(pixel);
    }
    let frame = image::RgbaImage::from_raw(width, height, pixels)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(frame)])))
}

#[cfg(windows)]
fn fetch(url: &Url) -> Option<Vec<u8>> {
    use std::{
        ffi::c_void,
        ptr::{null, null_mut},
        time::{Duration, Instant},
    };
    use windows_sys::Win32::Networking::WinHttp::*;

    struct Handle(*mut c_void);
    impl Handle {
        fn new(raw: *mut c_void) -> Option<Self> {
            (!raw.is_null()).then_some(Self(raw))
        }

        unsafe fn set(&self, option: u32, value: u32) -> bool {
            unsafe { WinHttpSetOption(self.0, option, (&raw const value).cast(), 4) != 0 }
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }

    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let mut resource = url.path().to_owned();
    if let Some(query) = url.query() {
        resource.push('?');
        resource.push_str(query);
    }
    let host = wide(url.host_str()?.trim_matches(['[', ']']));
    let resource = wide(&resource);
    let secure = if url.scheme() == "https" {
        WINHTTP_FLAG_SECURE
    } else {
        0
    };

    // Each click owns its handles. No ambient cookies, credentials or referrer
    // accompany the request. HTTP(S) redirects use WinHTTP's normal TLS policy.
    unsafe {
        let session = Handle::new(WinHttpOpen(
            null(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        if WinHttpSetTimeouts(session.0, 5000, 5000, 5000, 5000) == 0 {
            return None;
        }
        let connection = Handle::new(WinHttpConnect(
            session.0,
            host.as_ptr(),
            url.port_or_known_default()?,
            0,
        ))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            null(),
            resource.as_ptr(),
            null(),
            null(),
            null(),
            secure,
        ))?;
        if !request.set(
            WINHTTP_OPTION_AUTOLOGON_POLICY,
            WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
        ) || !request.set(
            WINHTTP_OPTION_DISABLE_FEATURE,
            WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION,
        ) || !request.set(WINHTTP_OPTION_MAX_HTTP_AUTOMATIC_REDIRECTS, 5)
            || WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(request.0, null_mut()) == 0
        {
            return None;
        }
        let mut status = 0u32;
        let mut size = 4;
        if WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&raw mut status).cast(),
            &mut size,
            null_mut(),
        ) == 0
            || !(200..300).contains(&status)
        {
            return None;
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        loop {
            let mut read = 0;
            if Instant::now() > deadline
                || WinHttpReadData(
                    request.0,
                    chunk.as_mut_ptr().cast(),
                    chunk.len() as u32,
                    &mut read,
                ) == 0
                || bytes.len() + read as usize > MAX_BYTES
            {
                return None;
            }
            if read == 0 {
                return Some(bytes);
            }
            bytes.extend_from_slice(&chunk[..read as usize]);
        }
    }
}

#[cfg(not(windows))]
fn fetch(_: &Url) -> Option<Vec<u8>> {
    None
}

#[cfg(test)]
mod tests {
    use super::{Cursor, MAX_DATA_URL, Source, decode_data, decode_svg};
    use gpui_kit::{DevicePixels, size};

    #[test]
    fn image_policy_does_not_grant_path_access_or_credentials() {
        for link in [
            "file:///private/picture.png",
            "../picture.png",
            "javascript:alert(1)",
            "https://x:y@example.test/a",
        ] {
            assert_eq!(Source::from_href(link), Source::Unavailable, "{link}");
        }
        assert!(
            matches!(Source::from_href("//example.test/a"), Source::Remote(url) if url.scheme() == "https")
        );
        assert!(
            matches!(Source::from_href("HTTP://example.test/a#anchor"), Source::Remote(url) if url.fragment().is_none())
        );
    }

    #[test]
    fn data_urls_decode_only_bounded_raster_images() {
        const PIXEL: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a8ioAAAAASUVORK5CYII=";
        assert!(matches!(Source::from_href(PIXEL), Source::Data(_)));
        // Encode with the same PNG implementation so this test checks the complete decoding path.
        let mut output = Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(3, 2)
            .write_to(&mut output, image::ImageFormat::Png)
            .unwrap();
        use base64::Engine as _;
        let encoded = base64::engine::general_purpose::STANDARD.encode(output.into_inner());
        assert_eq!(
            decode_data(&format!("data:image/png;base64,{encoded}"))
                .unwrap()
                .size(0),
            size(DevicePixels(3), DevicePixels(2))
        );
        assert!(decode_data("data:text/plain,%3Csvg/%3E").is_none());
        assert!(decode_data("data:image/png;base64,no-image").is_none());
        assert_eq!(
            Source::from_href(&format!("data:image/png,{}", "a".repeat(MAX_DATA_URL))),
            Source::Unavailable
        );
    }

    #[test]
    fn svg_data_preserves_shapes_and_drops_nested_resources() {
        use base64::Engine as _;

        let temporary = tempfile::tempdir().unwrap();
        let png = temporary.path().join("nested.png");
        image::RgbaImage::from_pixel(3, 2, image::Rgba([0, 255, 0, 255]))
            .save(&png)
            .unwrap();
        let external = png
            .to_string_lossy()
            .replace('&', "&amp;")
            .replace('"', "&quot;");
        let embedded =
            base64::engine::general_purpose::STANDARD.encode(std::fs::read(png).unwrap());
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="3" height="2"><rect width="3" height="2" fill="blue"/><image width="3" height="2" href="{external}"/><image width="3" height="2" href="data:image/png;base64,{embedded}"/></svg>"#
        );
        let encoded =
            percent_encoding::utf8_percent_encode(&svg, percent_encoding::NON_ALPHANUMERIC);
        let image = decode_data(&format!("data:image/svg+xml,{encoded}")).unwrap();
        assert_eq!(image.size(0), size(DevicePixels(3), DevicePixels(2)));
        assert_eq!(image.as_bytes(0).unwrap(), [255, 0, 0, 255].repeat(6));
        assert!(
            decode_svg(br#"<svg xmlns="http://www.w3.org/2000/svg" width="4097" height="2"/>"#)
                .is_none()
        );
    }
}
