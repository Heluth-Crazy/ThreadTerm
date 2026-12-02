//! WebView2 `CapturePreview` integration for browser feedback.

use std::io::Cursor;

use base64::Engine as _;
use futures::channel::mpsc::UnboundedSender;
use image::{GenericImageView, ImageFormat};
use webview2_com::{
    CapturePreviewCompletedHandler,
    Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
};
use webview2_windows::Win32::{
    Foundation::HGLOBAL,
    System::{
        Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream},
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
    },
};
use wry::WebViewExtWindows as _;

use super::design::{PageKey, PageTarget, Shot};
use super::{IssueRect, PageEvent};

pub(super) fn capture_preview(
    page: &wry::WebView,
    target: &PageTarget,
    key: PageKey,
    request: u64,
    events: UnboundedSender<PageEvent>,
) {
    let Ok(stream) = (unsafe { CreateStreamOnHGlobal(HGLOBAL::default(), true) }) else {
        let _ = events.unbounded_send(PageEvent::DesignScreenshot(
            key,
            request,
            Err("Could not create screenshot stream".into()),
        ));
        return;
    };
    let target = target.clone();
    let callback_stream = stream.clone();
    let callback_events = events.clone();
    let callback_key = key.clone();
    let callback = CapturePreviewCompletedHandler::create(Box::new(move |result| {
        let result = result
            .map_err(|error| error.to_string())
            .and_then(|_| read_stream(&callback_stream))
            .and_then(|png| {
                crop_png(
                    &png,
                    &target.rect,
                    target.viewport.width,
                    target.viewport.height,
                )
            });
        let _ = callback_events.unbounded_send(PageEvent::DesignScreenshot(
            callback_key,
            request,
            result,
        ));
        Ok(())
    }));
    let result = unsafe {
        page.webview().CapturePreview(
            COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
            &stream,
            &callback,
        )
    };
    if let Err(error) = result {
        let _ = events.unbounded_send(PageEvent::DesignScreenshot(
            key,
            request,
            Err(error.to_string()),
        ));
    }
}

fn read_stream(stream: &webview2_windows::Win32::System::Com::IStream) -> Result<Vec<u8>, String> {
    let global = unsafe { GetHGlobalFromStream(stream) }.map_err(|error| error.to_string())?;
    let len = unsafe { GlobalSize(global) };
    if len == 0 {
        return Err("The browser returned an empty screenshot".into());
    }
    let data = unsafe { GlobalLock(global) }.cast::<u8>();
    if data.is_null() {
        return Err("Could not read the browser screenshot".into());
    }
    let bytes = unsafe { std::slice::from_raw_parts(data, len).to_vec() };
    let _ = unsafe { GlobalUnlock(global) };
    Ok(bytes)
}

fn crop_png(
    png: &[u8],
    rect: &IssueRect,
    viewport_width: f64,
    viewport_height: f64,
) -> Result<Shot, String> {
    let image = image::load_from_memory_with_format(png, ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    let (width, height) = image.dimensions();
    let (x, y, crop_width, crop_height) =
        crop_rect(rect, viewport_width, viewport_height, width, height)
            .ok_or_else(|| "The selected element is outside the captured page".to_owned())?;
    let crop = image.crop_imm(x, y, crop_width, crop_height);
    let mut output = Cursor::new(Vec::new());
    crop.write_to(&mut output, ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    Ok(Shot {
        id: uuid::Uuid::new_v4().to_string(),
        png_data_url: format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(output.into_inner())
        ),
        width: crop_width,
        height: crop_height,
    })
}

/// Converts a CSS viewport rectangle into clipped screenshot pixels.
fn crop_rect(
    rect: &IssueRect,
    viewport_width: f64,
    viewport_height: f64,
    image_width: u32,
    image_height: u32,
) -> Option<(u32, u32, u32, u32)> {
    if viewport_width <= 0. || viewport_height <= 0. || rect.width <= 0. || rect.height <= 0. {
        return None;
    }
    let scale_x = f64::from(image_width) / viewport_width;
    let scale_y = f64::from(image_height) / viewport_height;
    let left = (rect.x * scale_x).floor().max(0.) as u32;
    let top = (rect.y * scale_y).floor().max(0.) as u32;
    let right = ((rect.x + rect.width) * scale_x)
        .ceil()
        .clamp(0., f64::from(image_width)) as u32;
    let bottom = ((rect.y + rect.height) * scale_y)
        .ceil()
        .clamp(0., f64::from(image_height)) as u32;
    (right > left && bottom > top).then(|| (left, top, right - left, bottom - top))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};

    #[test]
    fn converts_css_rect_at_device_scale() {
        let rect = IssueRect {
            x: 10.,
            y: 20.,
            width: 50.,
            height: 30.,
        };
        assert_eq!(
            crop_rect(&rect, 100., 100., 200, 200),
            Some((20, 40, 100, 60))
        );
    }

    #[test]
    fn clips_rect_to_preview_edges() {
        let rect = IssueRect {
            x: -10.,
            y: 80.,
            width: 30.,
            height: 40.,
        };
        assert_eq!(
            crop_rect(&rect, 100., 100., 100, 100),
            Some((0, 80, 20, 20))
        );
    }

    #[test]
    fn rejects_rect_fully_outside_preview_without_underflow() {
        let rect = IssueRect {
            x: 150.,
            y: 20.,
            width: 30.,
            height: 20.,
        };
        assert_eq!(crop_rect(&rect, 100., 100., 100, 100), None);
    }

    #[test]
    fn crop_png_roundtrip_preserves_scaled_distinctive_pixels() {
        let source = ImageBuffer::from_fn(4, 4, |x, y| Rgba([x as u8 * 40, y as u8 * 50, 17, 255]));
        let mut encoded = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(source)
            .write_to(&mut encoded, ImageFormat::Png)
            .unwrap();

        // This CSS rectangle is one logical viewport pixel at 2× device scale.
        let rect = IssueRect {
            x: 0.5,
            y: 0.,
            width: 1.,
            height: 1.,
        };
        let shot = crop_png(&encoded.into_inner(), &rect, 2., 2.).unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(
                shot.png_data_url
                    .strip_prefix("data:image/png;base64,")
                    .unwrap(),
            )
            .unwrap();
        let crop = image::load_from_memory_with_format(&bytes, ImageFormat::Png)
            .unwrap()
            .to_rgba8();

        assert_eq!(crop.dimensions(), (2, 2));
        assert_eq!(crop.get_pixel(0, 0).0, [40, 0, 17, 255]);
        assert_eq!(crop.get_pixel(1, 0).0, [80, 0, 17, 255]);
        assert_eq!(crop.get_pixel(0, 1).0, [40, 50, 17, 255]);
        assert_eq!(crop.get_pixel(1, 1).0, [80, 50, 17, 255]);
    }

    #[test]
    fn clips_scrolled_viewport_coordinates_at_fractional_dpi() {
        let rect = IssueRect {
            x: -4.,
            y: 16.,
            width: 32.,
            height: 80.,
        };
        assert_eq!(crop_rect(&rect, 100., 80., 125, 100), Some((0, 20, 35, 80)));
        assert_eq!(crop_rect(&rect, 100., 80., 150, 120), Some((0, 24, 42, 96)));
    }
}
