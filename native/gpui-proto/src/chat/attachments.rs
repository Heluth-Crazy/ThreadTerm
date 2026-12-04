use super::*;
use std::io::Read;
use std::path::{Path, PathBuf};

pub(super) fn join_drafts(first: &str, next: &str) -> String {
    match (first.is_empty(), next.is_empty()) {
        (true, _) => next.to_owned(),
        (_, true) => first.to_owned(),
        _ => format!("{first}\n\n{next}"),
    }
}

// The release runtime checks the complete data URLs, including the MIME prefix and base64 padding.
fn remaining_file_bytes(used: usize, mime: &str) -> usize {
    MAX_IMAGE_BYTES.saturating_sub(used + "data:;base64,".len() + mime.len()) / 4 * 3
}

/// A picture on the clipboard (#88).
pub(super) enum Picture {
    /// What GPUI read: a PNG or other encoded image, or the BMP it makes of a listed DIB.
    Image(Image),
    /// The device-independent bitmap Windows makes on request from a plain bitmap (PrintScreen and many screenshot
    /// tools leave only that, which GPUI's reader does not see).
    Dib(Vec<u8>),
}

/// A BMP file of a clipboard DIB: the 14-byte file header in front, whose pixel offset skips the info header, the
/// bit masks a 40-byte header leaves after itself (BI_BITFIELDS, BI_ALPHABITFIELDS) and the colour table.
fn bmp_of_dib(dib: &[u8]) -> Option<Vec<u8>> {
    let u32_at = |at: usize| dib.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let header = u32_at(0)? as usize;
    let bits = dib.get(14..16).map(|b| u16::from_le_bytes([b[0], b[1]]))?;
    let compression = u32_at(16)?;
    let used = u32_at(32).unwrap_or(0) as usize;
    if header < 12 || header >= dib.len() {
        return None;
    }
    let masks = match (header, compression) {
        (40, 3) => 12,
        (40, 6) => 16,
        _ => 0,
    };
    let colors = if bits <= 8 { if used == 0 { 1usize << bits } else { used } } else { used } * 4;
    let offset = 14 + header + masks + colors;
    let mut bmp = Vec::with_capacity(14 + dib.len());
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&u32::try_from(14 + dib.len()).ok()?.to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&u32::try_from(offset).ok()?.to_le_bytes());
    bmp.extend_from_slice(dib);
    Some(bmp)
}

fn png_of(decoded: ::image::ImageResult<::image::DynamicImage>, zh: bool) -> Result<Vec<u8>, String> {
    let decoded = decoded
        .map_err(|e| if zh { format!("无法读取剪贴板中的图片：{e}") } else { format!("The clipboard image could not be read: {e}") })?;
    let mut png = Vec::new();
    decoded.write_to(&mut std::io::Cursor::new(&mut png), ::image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(png)
}

/// A clipboard picture as an attachment the runtime accepts: PNG, JPEG, GIF and WebP stay as they are; a bitmap (and
/// any other format) becomes PNG.
fn clipboard_image_url(picture: &Picture, used: usize, zh: bool) -> Result<(String, Arc<Image>), String> {
    let (mime, format, bytes) = match picture {
        Picture::Image(image) => match image.format {
            ImageFormat::Png => ("image/png", ImageFormat::Png, image.bytes.clone()),
            ImageFormat::Jpeg => ("image/jpeg", ImageFormat::Jpeg, image.bytes.clone()),
            ImageFormat::Gif => ("image/gif", ImageFormat::Gif, image.bytes.clone()),
            ImageFormat::Webp => ("image/webp", ImageFormat::Webp, image.bytes.clone()),
            _ => ("image/png", ImageFormat::Png, png_of(::image::load_from_memory(&image.bytes), zh)?),
        },
        Picture::Dib(dib) => {
            let bmp = bmp_of_dib(dib).ok_or_else(|| if zh { "剪贴板中的位图无法读取".to_owned() } else { "The clipboard bitmap could not be read".to_owned() })?;
            ("image/png", ImageFormat::Png, png_of(::image::load_from_memory_with_format(&bmp, ::image::ImageFormat::Bmp), zh)?)
        }
    };
    let limit = remaining_file_bytes(used, mime);
    if bytes.is_empty() {
        return Err(if zh { "剪贴板中的图片是空的" } else { "The clipboard image is empty" }.into());
    }
    if bytes.len() > limit {
        return Err(if zh { format!("图片太大：最多还能附加 {limit} 字节") } else { format!("Too large: at most {limit} more bytes") });
    }
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok((format!("data:{mime};base64,{data}"), Arc::new(Image::from_bytes(format, bytes))))
}

/// The clipboard's device-independent bitmap, which Windows makes on request from a plain bitmap.
#[cfg(windows)]
fn clipboard_dib() -> Option<Vec<u8>> {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    const CF_DIB: u32 = 8;
    unsafe {
        if IsClipboardFormatAvailable(CF_DIB) == 0 || OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let handle = GetClipboardData(CF_DIB);
        let mut bytes = None;
        if !handle.is_null() {
            let data = GlobalLock(handle) as *const u8;
            if !data.is_null() {
                let size = GlobalSize(handle);
                if size > 0 {
                    bytes = Some(std::slice::from_raw_parts(data, size).to_vec());
                }
                GlobalUnlock(handle);
            }
        }
        CloseClipboard();
        bytes
    }
}

/// A copied file that is a picture by its name: it attaches (the unsupported kinds say so) rather than pasting its path.
fn picture_file(path: &Path) -> bool {
    path.extension().and_then(|s| s.to_str()).is_some_and(|extension| {
        matches!(
            extension.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "heic" | "heif" | "avif" | "ico"
        )
    })
}

/// What Ctrl+V does with the clipboard (#88, #93).
#[derive(Debug, PartialEq)]
enum Paste {
    /// Copied picture files (Explorer, and chat apps that copy a picture as its file): attached like picked files.
    Files(Vec<PathBuf>),
    Text(String),
    /// A copied picture with no file: a screenshot, or one copied from a page.
    Picture,
    Nothing,
}

/// Picture files first: whoever copies them means the pictures, even when the clipboard also carries text. Then text,
/// so Excel and Word copies keep their text over the bitmap they also carry. Then a bitmap. Other copied files paste
/// their paths, one per line.
fn paste_of(entries: &[ClipboardEntry], has_picture: bool) -> Paste {
    let files: Vec<PathBuf> = entries
        .iter()
        .filter_map(|entry| match entry {
            ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().iter().cloned()),
            _ => None,
        })
        .flatten()
        .collect();
    let (pictures, others): (Vec<PathBuf>, Vec<PathBuf>) = files.into_iter().partition(|path| picture_file(path));
    if !pictures.is_empty() {
        return Paste::Files(pictures);
    }
    let text: String = entries
        .iter()
        .filter_map(|entry| match entry {
            ClipboardEntry::String(string) => Some(string.text().to_string()),
            _ => None,
        })
        .collect();
    if !text.is_empty() {
        return Paste::Text(text);
    }
    if has_picture {
        return Paste::Picture;
    }
    if !others.is_empty() {
        return Paste::Text(others.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join("\n"));
    }
    Paste::Nothing
}

fn data_url_of(path: &Path, used: usize, zh: bool) -> Result<(String, Arc<Image>), String> {
    let (mime, format) = match path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "png" => ("image/png", ImageFormat::Png),
        "jpg" | "jpeg" => ("image/jpeg", ImageFormat::Jpeg),
        "gif" => ("image/gif", ImageFormat::Gif),
        "webp" => ("image/webp", ImageFormat::Webp),
        _ => {
            return Err(if zh { "支持 PNG、JPEG、GIF、WebP" } else { "use PNG, JPEG, GIF or WebP" }.into());
        }
    };
    let limit = remaining_file_bytes(used, mime);
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    file.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err(if zh { format!("此文件最多 {limit} 字节") } else { format!("at most {limit} file bytes remaining") });
    }
    if bytes.is_empty() {
        return Err(if zh { "空文件" } else { "empty file" }.into());
    }
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok((format!("data:{mime};base64,{data}"), Arc::new(Image::from_bytes(format, bytes))))
}

impl ChatView {
    /// Ctrl+V in the composer (#88, #93), as `paste_of` orders it. Text replaces the selection, as the input itself
    /// would; pictures, copied ones and copied picture files, attach like picked files.
    pub(super) fn paste_into_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.composer.read(cx).is_editable() {
            return;
        }
        let item = cx.read_from_clipboard();
        let entries = item.as_ref().map_or(&[][..], |item| item.entries());
        let image = entries.iter().find_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(Picture::Image(image.clone())),
            _ => None,
        });
        // A plain bitmap (PrintScreen) is not among GPUI's entries; ask Windows for it only when it matters.
        #[cfg(windows)]
        let image = image.or_else(|| {
            entries
                .iter()
                .all(|entry| matches!(entry, ClipboardEntry::ExternalPaths(_)))
                .then(clipboard_dib)
                .flatten()
                .map(Picture::Dib)
        });
        match paste_of(entries, image.is_some()) {
            Paste::Files(paths) => {
                if self.writable(cx) {
                    self.attach_paths(paths, cx);
                } else {
                    self.notice = Some(if self.zh { "现在无法添加图片。" } else { "Images cannot be added now." }.into());
                    cx.notify();
                }
            }
            Paste::Text(text) => self.composer.update(cx, |input, cx| input.replace(text, window, cx)),
            Paste::Picture => {
                if let Some(picture) = image {
                    self.attach_clipboard_image(picture, cx);
                }
            }
            Paste::Nothing => {}
        }
    }

    fn attach_clipboard_image(&mut self, image: Picture, cx: &mut Context<Self>) {
        let zh = self.zh;
        if !self.writable(cx) {
            self.notice = Some(if zh { "现在无法添加图片。" } else { "Images cannot be added now." }.into());
            cx.notify();
            return;
        }
        if self.attachments.len() >= MAX_IMAGES {
            self.notice = Some(if zh { "未添加截图（最多四张图片）" } else { "Screenshot not added (four images maximum)" }.into());
            cx.notify();
            return;
        }
        let used = self.attachments.iter().map(|(url, _)| url.len()).sum::<usize>();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { clipboard_image_url(&image, used, zh) }).await;
            let _ = this.update(cx, |this, cx| {
                let outcome = result.and_then(|(url, image)| {
                    let used = this.attachments.iter().map(|(url, _)| url.len()).sum::<usize>();
                    if this.attachments.len() >= MAX_IMAGES {
                        return Err(if zh { "最多四张图片".to_owned() } else { "four images maximum".to_owned() });
                    }
                    if used + url.len() > MAX_IMAGE_BYTES {
                        return Err(if zh { "图片总大小超出上限".to_owned() } else { "the images are too large together".to_owned() });
                    }
                    this.attachments.push((url, image));
                    Ok(())
                });
                match outcome {
                    Ok(()) => this.show_added(if zh { "已添加截图".to_owned() } else { "Screenshot added".to_owned() }),
                    Err(reason) => {
                        this.notice = Some(if zh { format!("未添加截图（{reason}）") } else { format!("Screenshot not added ({reason})") })
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// "Added …" is news, not a problem: the muted status line (gone at the next edit), not the red notice, which
    /// would also outrank it, so a stale notice goes too.
    fn show_added(&mut self, message: String) {
        self.notice = None;
        self.status_message = Some(message);
    }

    pub(super) fn attach(&mut self, cx: &mut Context<Self>) {
        let zh = self.zh;
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(if zh { "添加图片" } else { "Add images" }.into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.attach_paths(paths, cx));
        })
        .detach();
    }

    /// Picture files, picked with + or pasted (#93), become attachments one by one; the status line names them and
    /// the notice says which were skipped and why.
    fn attach_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let zh = self.zh;
        cx.spawn(async move |this, cx| {
            let mut added = Vec::new();
            let mut skipped = Vec::new();
            for path in paths {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let Ok((count, used)) = this.update(cx, |this, _| {
                    (this.attachments.len(), this.attachments.iter().map(|(url, _)| url.len()).sum::<usize>())
                }) else {
                    return;
                };
                let max_count = if zh { "最多四张图片" } else { "four images maximum" };
                if count >= MAX_IMAGES {
                    skipped.push(format!("{name} ({max_count})"));
                    continue;
                }
                let result = cx.background_spawn(async move { data_url_of(&path, used, zh) }).await;
                let applied = this.update(cx, |this, cx| {
                    let (url, image) = result?;
                    if this.attachments.len() >= MAX_IMAGES {
                        return Err(max_count.into());
                    }
                    let used = this.attachments.iter().map(|(url, _)| url.len()).sum::<usize>();
                    if used + url.len() > MAX_IMAGE_BYTES {
                        let mime = url.trim_start_matches("data:").split(';').next().unwrap_or("image/png");
                        let limit = remaining_file_bytes(used, mime);
                        return Err(if zh {
                            format!("此文件最多 {limit} 字节")
                        } else {
                            format!("at most {limit} file bytes remaining")
                        });
                    }
                    this.attachments.push((url, image));
                    cx.notify();
                    Ok(())
                });
                match applied {
                    Ok(Ok(())) => added.push(name),
                    Ok(Err(reason)) => skipped.push(format!("{name} ({reason})")),
                    Err(_) => return,
                }
            }
            let _ = this.update(cx, |this, cx| {
                let mut lines = Vec::new();
                if !added.is_empty() {
                    lines.push(format!("{} {}", if zh { "已添加" } else { "Added" }, added.join(", ")));
                }
                if skipped.is_empty() {
                    this.show_added(lines.join(" · "));
                } else {
                    lines.push(format!("{} {}", if zh { "未添加" } else { "Skipped" }, skipped.join(", ")));
                    this.notice = Some(lines.join(" · "));
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_IMAGE_BYTES, Paste, Picture, clipboard_image_url, join_drafts, paste_of, remaining_file_bytes};
    use gpui_kit::{Image, ImageFormat};

    /// #88: Windows screenshot tools put a DIB on the clipboard, which GPUI reads as BMP: it becomes a PNG attachment.
    #[test]
    fn a_clipboard_bitmap_becomes_a_png_attachment() {
        let mut bmp = Vec::new();
        ::image::RgbaImage::from_pixel(3, 2, ::image::Rgba([10, 20, 30, 255]))
            .write_to(&mut std::io::Cursor::new(&mut bmp), ::image::ImageFormat::Bmp)
            .unwrap();
        // The DIB Windows makes of a plain bitmap is the BMP without its 14-byte file header.
        let (url, from_dib) = clipboard_image_url(&Picture::Dib(bmp[14..].to_vec()), 0, true).unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        assert_eq!(::image::load_from_memory(&from_dib.bytes).unwrap().width(), 3);
        let (url, image) = clipboard_image_url(&Picture::Image(Image::from_bytes(ImageFormat::Bmp, bmp)), 0, true).unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        assert_eq!(image.format, ImageFormat::Png);
        let png = ::image::load_from_memory(&image.bytes).unwrap();
        assert_eq!((png.width(), png.height()), (3, 2));
        // A PNG stays as it is; an unreadable one says so.
        let (url, _) = clipboard_image_url(&Picture::Image(Image::from_bytes(ImageFormat::Png, image.bytes.clone())), 0, false).unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        assert!(clipboard_image_url(&Picture::Image(Image::from_bytes(ImageFormat::Bmp, vec![1, 2, 3])), 0, true).is_err());
        assert!(clipboard_image_url(&Picture::Dib(vec![1, 2, 3]), 0, true).is_err());
    }

    #[test]
    fn copied_picture_files_attach_instead_of_pasting_their_paths() {
        use gpui_kit::{ClipboardEntry, ClipboardString, ExternalPaths};
        use std::path::PathBuf;
        let files = |names: &[&str]| ClipboardEntry::ExternalPaths(ExternalPaths(names.iter().map(PathBuf::from).collect()));
        let text = |value: &str| ClipboardEntry::String(ClipboardString::new(value.to_owned()));
        // An Explorer copy of pictures: no text, the files.
        assert_eq!(
            paste_of(&[files(&[r"D:\shots\a.PNG", r"D:\shots\b.jpg"])], false),
            Paste::Files(vec![PathBuf::from(r"D:\shots\a.PNG"), PathBuf::from(r"D:\shots\b.jpg")])
        );
        // A chat app copies a picture as its file and a bitmap: the file.
        assert_eq!(paste_of(&[files(&[r"C:\tmp\x.webp"])], true), Paste::Files(vec![PathBuf::from(r"C:\tmp\x.webp")]));
        // Mixed: the pictures attach; other files are not pasted with them.
        assert_eq!(paste_of(&[files(&["a.txt", "b.gif"])], false), Paste::Files(vec![PathBuf::from("b.gif")]));
        // Other files paste their paths, one per line.
        assert_eq!(paste_of(&[files(&["a.txt", "b.rs"])], false), Paste::Text("a.txt\nb.rs".into()));
        // Text wins over a bitmap (Excel, Word); a bitmap wins over non-picture paths.
        assert_eq!(paste_of(&[text("cell"), ClipboardEntry::Image(gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, vec![1]))], true), Paste::Text("cell".into()));
        assert_eq!(paste_of(&[files(&["a.txt"])], true), Paste::Picture);
        assert_eq!(paste_of(&[], true), Paste::Picture);
        assert_eq!(paste_of(&[], false), Paste::Nothing);
    }

    #[test]
    fn raw_file_budget_matches_runtime_at_base64_padding_boundaries() {
        for used in [0, 1, 12431, MAX_IMAGE_BYTES - 100] {
            for mime in ["image/png", "image/jpeg", "image/webp"] {
                let limit = remaining_file_bytes(used, mime);
                let base = used + format!("data:{mime};base64,").len();
                assert!(base + limit.div_ceil(3) * 4 <= MAX_IMAGE_BYTES);
                assert!(base + (limit + 1).div_ceil(3) * 4 > MAX_IMAGE_BYTES);
            }
        }
        assert_eq!(remaining_file_bytes(0, "image/png"), 3_145_710);
    }

    #[test]
    fn recovery_keeps_both_drafts_in_order() {
        assert_eq!(join_drafts("sent", "next"), "sent\n\nnext");
        assert_eq!(join_drafts("", "next"), "next");
        assert_eq!(join_drafts("sent", ""), "sent");
    }
}
