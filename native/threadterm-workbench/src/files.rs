use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use gpui_kit::component::input::{InputEvent, RopeExt};

impl Workbench {
    pub(super) fn list(&mut self, dir: String, cx: &mut Context<Self>) {
        let params = self.scope.params(json!({"path":dir}));
        self.request(
            format!("tree/{dir}"),
            self.client.call("filesystem.list", params),
            move |this, entries, cx| {
                this.tree.insert(dir, entries);
                cx.notify()
            },
            cx,
        )
    }
    pub(super) fn toggle_dir(&mut self, path: String, cx: &mut Context<Self>) {
        self.tree.selected = Some(path.clone());
        if !self.tree.expanded.remove(&path) {
            self.tree.expanded.insert(path.clone());
            self.list(path, cx)
        }
        cx.notify()
    }
    pub(super) fn dirty(&self, cx: &App) -> bool {
        matches!(&self.detail, Detail::Text(b) if b.state.read(cx).text() != b.saved.as_str())
    }
    pub(super) fn leave_detail(&mut self, cx: &mut Context<Self>) {
        let detail = std::mem::replace(&mut self.detail, Detail::Loading);
        if let (Some(Target::File(path)), Detail::Text(b)) = (self.target.take(), detail)
            && b.state.read(cx).text() != b.saved.as_str()
        {
            self.drafts.insert((self.scope.clone(), path), b);
        }
        self.tickets.remove("detail");
        self.loaded = None;
        self.confirm_reload = false;
        self.jump = None;
        self.issue = None;
        cx.notify()
    }
    pub fn open_file(
        &mut self,
        path: String,
        location: Option<(u32, u32)>,
        cx: &mut Context<Self>,
    ) {
        self.leave_detail(cx);
        self.visible = true;
        self.tree.selected = Some(path.clone());
        for (slash, _) in path.match_indices('/') {
            self.tree.expanded.insert(path[..slash].to_owned());
        }
        self.target = Some(Target::File(path.clone()));
        self.jump = location
            .map(|(line, col)| Position::new(line.saturating_sub(1), col.saturating_sub(1)));
        if let Some(b) = self.drafts.remove(&(self.scope.clone(), path.clone())) {
            self.detail = Detail::Text(b)
        } else {
            self.read_file(path, cx)
        }
        cx.notify()
    }
    pub(super) fn read_file(&mut self, path: String, cx: &mut Context<Self>) {
        let params = self.scope.params(json!({"path":path}));
        if matches!(
            path.rsplit('.')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "gif"
        ) {
            let read = self.client.call::<model::Asset>("filesystem.image", params);
            let decode = cx.background_spawn(async move {
                let asset = read.await?;
                let format = match asset.mime.as_str() {
                    "image/png" => ImageFormat::Png,
                    "image/jpeg" => ImageFormat::Jpeg,
                    "image/gif" => ImageFormat::Gif,
                    "image/webp" => ImageFormat::Webp,
                    other => anyhow::bail!("Unsupported image format {other}"),
                };
                Ok::<_, anyhow::Error>(Arc::new(Image::from_bytes(
                    format,
                    STANDARD.decode(asset.data)?,
                )))
            });
            self.request(
                "detail",
                decode,
                |this, img, _| this.detail = Detail::Image(img),
                cx,
            );
        } else {
            let client = self.client.clone();
            let read = async move {
                match client
                    .call::<Document>("filesystem.read", params.clone())
                    .await
                {
                    Ok(doc) => Ok(Loaded::Text(doc)),
                    Err(error) if error.to_string().contains("file_too_large") => {
                        let mut params = params;
                        params["offset"] = json!(0);
                        params["maxBytes"] = json!(PAGE_SIZE);
                        Ok(Loaded::Page(
                            client.call("filesystem.readWindow", params).await?,
                        ))
                    }
                    Err(e) => Err(e),
                }
            };
            self.request(
                "detail",
                read,
                |this, doc, cx| {
                    let unchanged = matches!((&doc,&this.detail), (Loaded::Text(doc),Detail::Text(b)) if doc.fingerprint==b.fingerprint);
                    if !unchanged && !this.dirty(cx) {
                        this.loaded = Some(doc)
                    }
                },
                cx,
            )
        }
    }
    pub(super) fn jump_to_percent(&mut self, cx: &mut Context<Self>) {
        let Detail::Page(page, _) = &self.detail else {
            return;
        };
        let Ok(percent) = self.page_percent.read(cx).value().trim().parse::<f64>() else {
            return;
        };
        if percent.is_finite() {
            let offset = (page.size as f64 * percent.clamp(0., 100.) / 100.) as u64;
            self.read_page(offset.min(page.size.saturating_sub(PAGE_SIZE)), cx);
        }
    }
    pub(super) fn read_page(&mut self, offset: u64, cx: &mut Context<Self>) {
        let (Some(target), Detail::Page(page, _)) = (&self.target, &self.detail) else {
            return;
        };
        let args = self.scope.params(json!({
            "path": target.path(),
            "offset": offset,
            "changeToken": page.change_token,
            "maxBytes": PAGE_SIZE
        }));
        self.request(
            "detail",
            self.client.call("filesystem.readWindow", args),
            |this, page, _| this.loaded = Some(Loaded::Page(page)),
            cx,
        )
    }
    pub(super) fn prepare_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(load), Some(target)) = (self.loaded.take(), &self.target) {
            self.detail = match load {
                Loaded::Text(doc) => {
                    let state = cx.new(|cx| {
                        EditorState::new(window, cx)
                            .language(language(target.path()))
                            .line_number(true)
                            .soft_wrap(false)
                            .default_value(doc.content.clone())
                    });
                    let sub = cx.subscribe(&state, |_, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify()
                        }
                    });
                    Detail::Text(Buffer {
                        state,
                        saved: doc.content,
                        fingerprint: doc.fingerprint,
                        readonly: doc.readonly,
                        _subscription: sub,
                    })
                }
                Loaded::Page(mut page) => {
                    let percent = page.start as f64 * 100. / page.size.max(1) as f64;
                    self.page_percent
                        .update(cx, |s, cx| s.set_value(format!("{percent:.1}"), window, cx));
                    let content = std::mem::take(&mut page.content);
                    let state = cx.new(|cx| {
                        EditorState::new(window, cx)
                            .line_number(false)
                            .soft_wrap(false)
                            .default_value(content)
                    });
                    Detail::Page(page, state)
                }
            }
        }
        if let Detail::Text(b) = &self.detail
            && let Some(position) = self.jump.take()
        {
            b.state.update(cx, |s, cx| {
                // The wire counts UTF-16 code units. GPUI takes a Unicode scalar column.
                let line = position
                    .line
                    .min(s.text().lines_len().saturating_sub(1) as u32);
                let mut units = 0;
                let column = s
                    .text()
                    .slice_line(line as usize)
                    .chars()
                    .take_while(|ch| {
                        units += ch.len_utf16();
                        units <= position.character as usize
                    })
                    .count();
                s.set_cursor_position(Position::new(line, column as u32), window, cx);
            });
        }
    }
    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(Target::File(path)), Detail::Text(b)) = (&self.target, &self.detail) else {
            return;
        };
        if self.busy || b.readonly || !self.dirty(cx) {
            return;
        }
        let path = path.clone();
        let args = self.scope.params(json!({
            "path": path,
            "expectedFingerprint": b.fingerprint,
            "content": b.state.read(cx).value().to_string(),
            "operationId": uuid::Uuid::new_v4().to_string()
        }));
        self.busy = true;
        self.issue = None;
        self.tickets.remove("detail");
        self.loaded = None;
        self.request(
            "mutation",
            self.client.call("filesystem.write", args),
            move |this, doc: Document, cx| {
                let buffer = if this.target == Some(Target::File(path.clone())) {
                    match &mut this.detail {
                        Detail::Text(b) => Some(b),
                        _ => None,
                    }
                } else {
                    this.drafts.get_mut(&(this.scope.clone(), path.clone()))
                };
                if let Some(b) = buffer {
                    b.saved = doc.content;
                    b.fingerprint = doc.fingerprint;
                }
                let key = (this.scope.clone(), path);
                if this
                    .drafts
                    .get(&key)
                    .is_some_and(|b| b.state.read(cx).text() == b.saved.as_str())
                {
                    this.drafts.remove(&key);
                }
                if this.target.is_none() {
                    this.refresh(cx)
                }
            },
            cx,
        )
    }
}
