use super::*;
use std::io::Read;
use std::path::Path;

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
                if !skipped.is_empty() {
                    lines.push(format!("{} {}", if zh { "未添加" } else { "Skipped" }, skipped.join(", ")));
                }
                this.notice = Some(lines.join(" · "));
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_IMAGE_BYTES, join_drafts, remaining_file_bytes};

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
