//! Main-compatible local storage for Settings background pictures.
//!
//! Images are normalized to WebP and addressed by the SHA-256 of their stored
//! bytes. F3 can load `<profile>/backgrounds/<id>.webp` directly and use the
//! manifest for names and dimensions.

use anyhow::{Context as _, Result, ensure};
use image::{ImageFormat, ImageReader};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
};

static MANIFEST_MUTATION: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) const MAX_SOURCE_BYTES: u64 = 40 * 1024 * 1024;
pub(crate) const MAX_STORED_BYTES: usize = 16 * 1024 * 1024;
const MAX_IMAGES: usize = 100;
const MAX_EDGE: u32 = 3840;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct BackgroundImage {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
    #[serde(rename = "importedAt")]
    pub imported_at: String,
    #[serde(default)]
    pub stats: Value,
    #[serde(default)]
    pub variants: Value,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

#[derive(Default, Deserialize, Serialize)]
struct Manifest {
    version: u8,
    images: Vec<BackgroundImage>,
}

/// The profile whose `backgrounds/` the window reads (`shell/background.rs`): the desktop app's, so both apps share
/// pictures. Settings imported into the native data folder before 11-30, where the window never looked, so a picture
/// chosen here did not show.
pub(crate) fn profile_root() -> Option<PathBuf> {
    std::env::var_os("THREADTERM_V3_USER_DATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("APPDATA").map(|appdata| PathBuf::from(appdata).join("ThreadTerm"))
        })
}

fn folder(root: &Path) -> PathBuf {
    root.join("backgrounds")
}
fn manifest_path(root: &Path) -> PathBuf {
    folder(root).join("manifest.json")
}

fn load(root: &Path) -> Result<Manifest> {
    let path = manifest_path(root);
    if !path.exists() {
        return Ok(Manifest {
            version: 1,
            images: Vec::new(),
        });
    }
    let manifest: Manifest =
        serde_json::from_slice(&fs::read(&path).context("read background manifest")?)
            .context("parse background manifest")?;
    ensure!(manifest.version == 1, "unsupported background manifest");
    Ok(manifest)
}

fn save(root: &Path, manifest: &Manifest) -> Result<()> {
    let dir = folder(root);
    fs::create_dir_all(&dir).context("create background folder")?;
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    serde_json::to_writer_pretty(&mut temp, manifest)?;
    temp.persist(manifest_path(root))
        .map(|_| ())
        .map_err(|e| e.error.into())
}

/// A package import reports whether it added a manifest record and image file.
/// Callers use this to clean up only data that their failed transaction created.
#[derive(Clone, Debug)]
pub(crate) struct StoredImport {
    pub record: BackgroundImage,
    pub created: bool,
}

pub(crate) fn list(root: &Path) -> Result<Vec<BackgroundImage>> {
    let _guard = MANIFEST_MUTATION.lock().expect("background manifest lock");
    Ok(load(root)?.images)
}

pub(crate) fn read_stored(root: &Path, id: &str) -> Result<Vec<u8>> {
    ensure!(valid_id(id), "theme_pack_invalid_image");
    let _guard = MANIFEST_MUTATION.lock().expect("background manifest lock");
    let manifest = load(root)?;
    ensure!(
        manifest.images.iter().any(|image| image.id == id),
        "theme_pack_invalid_image"
    );
    let bytes =
        fs::read(folder(root).join(format!("{id}.webp"))).context("theme_pack_invalid_image")?;
    ensure!(bytes.len() <= MAX_STORED_BYTES, "theme_pack_too_large");
    ensure!(
        format!("{:x}", Sha256::digest(&bytes)) == id,
        "theme_pack_invalid_image"
    );
    Ok(bytes)
}

/// Stores an already normalized WebP from a v2 theme pack. The stored hash is
/// authoritative, preventing a pack's claimed image id from escaping its file.
pub(crate) fn import_webp(root: &Path, name: &str, bytes: &[u8]) -> Result<StoredImport> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_STORED_BYTES,
        "theme_pack_too_large"
    );
    let id = format!("{:x}", Sha256::digest(bytes));
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .context("theme_pack_invalid_image")?;
    ensure!(
        reader.format() == Some(ImageFormat::WebP),
        "theme_pack_invalid_image"
    );
    let image = reader.decode().context("theme_pack_invalid_image")?;
    ensure!(
        image.width() > 0 && image.height() > 0,
        "theme_pack_invalid_image"
    );
    ensure!(
        image.width().max(image.height()) <= MAX_EDGE,
        "theme_pack_invalid_image"
    );

    let _guard = MANIFEST_MUTATION.lock().expect("background manifest lock");
    let mut manifest = load(root)?;
    if let Some(record) = manifest.images.iter().find(|image| image.id == id) {
        return Ok(StoredImport {
            record: record.clone(),
            created: false,
        });
    }
    ensure!(manifest.images.len() < MAX_IMAGES, "background_image_limit");
    let dir = folder(root);
    fs::create_dir_all(&dir).context("create background folder")?;
    let image_path = dir.join(format!("{id}.webp"));
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    use std::io::Write as _;
    temp.write_all(bytes)?;
    temp.persist(&image_path).map_err(|error| error.error)?;
    let record = BackgroundImage {
        id,
        name: name.chars().take(80).collect(),
        width: image.width(),
        height: image.height(),
        bytes: bytes.len(),
        imported_at: chrono::Utc::now().to_rfc3339(),
        stats: serde_json::json!({"dark": [], "bright": []}),
        variants: serde_json::json!({}),
        extra: Default::default(),
    };
    manifest.images.push(record.clone());
    if let Err(error) = save(root, &manifest) {
        let _ = fs::remove_file(&image_path);
        return Err(error);
    }
    Ok(StoredImport {
        record,
        created: true,
    })
}

/// Removes one transaction-created picture only when the caller's newest
/// settings snapshot says no theme references it. The predicate runs while the
/// manifest lock is held, closing the import-cleanup race.
pub(crate) fn remove_if_unreferenced(
    root: &Path,
    id: &str,
    is_referenced: impl FnOnce() -> bool,
) -> Result<bool> {
    ensure!(valid_id(id), "theme_pack_invalid_image");
    let _guard = MANIFEST_MUTATION.lock().expect("background manifest lock");
    if is_referenced() {
        return Ok(false);
    }
    let mut manifest = load(root)?;
    let Some(index) = manifest.images.iter().position(|image| image.id == id) else {
        return Ok(false);
    };
    manifest.images.remove(index);
    save(root, &manifest)?;
    // Commit the manifest first. A delete failure leaves an unreachable file
    // that can be retried later, while deleting first could leave a live
    // manifest record pointing to a missing image after a save failure.
    let image_path = folder(root).join(format!("{id}.webp"));
    if image_path.is_file() {
        fs::remove_file(&image_path).context("remove unused background picture")?;
    }
    Ok(true)
}

fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Imports one supported local picture. The image is bounded before encoding,
/// then written before its manifest entry so a successful settings patch never
/// points at a missing image.
pub(crate) fn import(root: &Path, path: &Path) -> Result<BackgroundImage> {
    let _guard = MANIFEST_MUTATION.lock().expect("background manifest lock");
    let metadata = fs::metadata(path).context("inspect background picture")?;
    ensure!(
        metadata.is_file(),
        "background_image_unreadable: not a file"
    );
    ensure!(
        metadata.len() <= MAX_SOURCE_BYTES,
        "background_image_too_large"
    );
    let reader = ImageReader::open(path)
        .context("background_image_unreadable")?
        .with_guessed_format()
        .context("background_image_unsupported")?;
    let mut image = reader.decode().context("background_image_unsupported")?;
    if image.width().max(image.height()) > MAX_EDGE {
        let scale = MAX_EDGE as f64 / image.width().max(image.height()) as f64;
        image = image.resize(
            (image.width() as f64 * scale).round() as u32,
            (image.height() as f64 * scale).round() as u32,
            image::imageops::FilterType::Lanczos3,
        );
    }
    let mut bytes = Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, ImageFormat::WebP)
        .context("background_image_unreadable")?;
    let bytes = bytes.into_inner();
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_STORED_BYTES,
        "background_image_too_large"
    );
    let id = format!("{:x}", Sha256::digest(&bytes));
    let mut manifest = load(root)?;
    if let Some(existing) = manifest.images.iter().find(|image| image.id == id) {
        return Ok(existing.clone());
    }
    ensure!(manifest.images.len() < MAX_IMAGES, "background_image_limit");
    let dir = folder(root);
    fs::create_dir_all(&dir).context("create background folder")?;
    let image_path = dir.join(format!("{id}.webp"));
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    use std::io::Write as _;
    temp.write_all(&bytes)?;
    temp.persist(&image_path).map_err(|e| e.error)?;
    let record = BackgroundImage {
        id,
        name: path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .take(80)
            .collect(),
        width: image.width(),
        height: image.height(),
        bytes: bytes.len(),
        imported_at: chrono::Utc::now().to_rfc3339(),
        stats: serde_json::json!({"dark": [], "bright": []}),
        variants: serde_json::json!({}),
        extra: Default::default(),
    };
    manifest.images.push(record.clone());
    if let Err(error) = save(root, &manifest) {
        let _ = fs::remove_file(&image_path);
        return Err(error);
    }
    Ok(record)
}

// The editor lives beside the storage implementation because it is responsible
// for preserving the exact eight-key runtime layer contract while users preview
// changes. Appearance owns the surrounding page and calls `backgrounds`.
use super::theme;
use super::*;
use threadterm_client::protocol::Settings;

fn preview_image(id: &str, blur: i64) -> Option<Arc<RenderImage>> {
    thread_local! {
        static PREVIEWS: std::cell::RefCell<std::collections::VecDeque<(String, Arc<RenderImage>)>> = Default::default();
    }
    PREVIEWS.with(|previews| {
        let mut previews = previews.borrow_mut();
        let cache_key = format!("{id}:{blur}");
        if let Some((_, image)) = previews.iter().find(|(cached, _)| cached == &cache_key) {
            return Some(image.clone());
        }
        // Stored backgrounds are always loaded through the app's manifest. The
        // preview never opens a path supplied by a theme or a field value.
        let bytes = read_stored(&profile_root()?, id).ok()?;
        let image = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?
            .decode()
            .ok()?
            .thumbnail(160, 90)
            .into_rgba8();
        let image = if blur > 0 {
            image::imageops::fast_blur(&image, (blur as f32 * 0.5).min(20.))
        } else {
            image
        };
        let mut image = image;
        for pixel in image.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        let image = Arc::new(RenderImage::new([image::Frame::new(image)]));
        if previews.len() >= 12 {
            previews.pop_front();
        }
        previews.push_back((cache_key, image.clone()));
        Some(image)
    })
}

fn default_layer(image: &str) -> Value {
    serde_json::json!({
        "image": image,
        "opacity": 100,
        "blur": 0,
        "overlay": 0,
        "fit": "cover",
        "focusX": 50,
        "focusY": 50,
        "scale": 100,
    })
}

fn layer_number(layer: &Value, key: &str, default: i64) -> i64 {
    layer[key].as_i64().unwrap_or(default)
}

impl Dialog {
    fn background_copy_name(base: &str, themes: &Value) -> String {
        (1..)
            .map(|number| {
                if number == 1 {
                    format!("{base} (custom)")
                } else {
                    format!("{base} (custom {number})")
                }
            })
            .find(|name| themes.get(name).is_none())
            .unwrap()
    }

    fn current_background_layer(&self, settings: &Settings) -> Option<Value> {
        theme::selection(settings)
            .strip_prefix("custom:")
            .and_then(|name| settings.extra.get("customThemes")?.get(name))
            .and_then(|token| token.get("backgrounds")?.get("window"))
            .cloned()
    }

    /// Prefer the latest local preview while a sequence of controls is queued.
    /// The server snapshot can be one gesture behind a rapid keyboard or slider
    /// sequence, whereas this draft always contains the complete layer.
    fn editable_background_layer(&self, settings: &Settings) -> Option<Value> {
        let draft = &self.draft["backgroundEditor"];
        if draft["selection"].as_str() == Some(theme::selection(settings)) {
            let selection = draft["patch"]["themeSelection"].as_str()?;
            if let Some(name) = selection.strip_prefix("custom:") {
                if let Some(layer) =
                    draft["patch"]["customThemes"][name]["backgrounds"]["window"].as_object()
                {
                    return Some(Value::Object(layer.clone()));
                }
            }
        }
        self.current_background_layer(settings)
    }

    fn background_patch(&self, layer: Option<Value>, cx: &App) -> Value {
        let settings = &self.store.read(cx).settings;
        let mut themes = settings
            .extra
            .get("customThemes")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let selection = theme::selection(settings);
        let name = selection
            .strip_prefix("custom:")
            .filter(|name| themes.get(*name).is_some())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                Self::background_copy_name(&theme::concrete(settings, self.p.dark).name, &themes)
            });
        if themes.get(&name).is_none() {
            themes[&name] =
                super::appearance::copied_theme(self.p, &theme::concrete(settings, self.p.dark).id);
        }
        let token = &mut themes[&name];
        let mut backgrounds = token["backgrounds"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        if let Some(layer) = layer {
            backgrounds.insert("window".into(), layer);
        } else {
            backgrounds.remove("window");
        }
        if backgrounds.is_empty() {
            token
                .as_object_mut()
                .expect("custom theme tokens")
                .remove("backgrounds");
        } else {
            token["backgrounds"] = Value::Object(backgrounds);
        }
        serde_json::json!({"customThemes": themes, "themeSelection": format!("custom:{name}")})
    }

    fn stage_background(&mut self, layer: Value, cx: &mut Context<Self>) {
        let selected = theme::selection(&self.store.read(cx).settings).to_owned();
        let patch = self.background_patch(Some(layer), cx);
        self.draft["backgroundEditor"] = serde_json::json!({"selection": selected, "patch": patch});
        self.update_appearance_preview(cx);
        cx.notify();
    }

    fn commit_background(&mut self, cx: &mut Context<Self>) {
        let patch = self.draft["backgroundEditor"]["patch"].clone();
        if patch.is_null() {
            return;
        }
        let expected = patch.clone();
        self.appearance_patch_then(
            patch,
            move |dialog, cx| {
                if dialog.draft["backgroundEditor"]["patch"] == expected {
                    dialog.draft["backgroundEditor"] = Value::Null;
                }
                dialog.update_appearance_preview(cx);
            },
            cx,
        );
    }

    fn update_background_number(
        &mut self,
        key: &'static str,
        value: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = self.store.read(cx).settings.clone();
        let mut layer = self
            .editable_background_layer(&settings)
            .unwrap_or_else(|| default_layer(""));
        if layer["image"].as_str().map_or(true, str::is_empty) {
            return;
        }
        layer[key] = serde_json::json!(value);
        if let Some(input) = self.fields.get(&format!("background-{key}-value")) {
            input.update(cx, |input, cx| input.set_value(value.to_string(), w, cx));
        }
        self.stage_background(layer, cx);
        self.commit_background(cx);
    }

    fn preview_background_number(
        &mut self,
        key: &'static str,
        value: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = self.store.read(cx).settings.clone();
        let Some(mut layer) = self.editable_background_layer(&settings) else {
            return;
        };
        layer[key] = serde_json::json!(value);
        if let Some(input) = self.fields.get(&format!("background-{key}-value")) {
            input.update(cx, |input, cx| input.set_value(value.to_string(), w, cx));
        }
        self.stage_background(layer, cx);
    }

    fn background_number_input(
        &mut self,
        key: &'static str,
        value: i64,
        low: i64,
        high: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let id = format!("background-{key}-value");
        let first = !self.fields.contains_key(&id);
        let field = self.field(&id, &value.to_string(), w, cx);
        if first {
            self._subscriptions.push(cx.subscribe_in(
                &field,
                w,
                move |dialog, input, event: &InputEvent, w, cx| {
                    if !matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        return;
                    }
                    let Ok(value) = input.read(cx).value().trim().parse::<i64>() else {
                        return;
                    };
                    dialog.update_background_number(key, value.clamp(low, high), w, cx);
                },
            ));
        }
        field
    }

    fn background_slider(
        &mut self,
        key: &'static str,
        value: i64,
        low: i64,
        high: i64,
        p: Palette,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::base::Slider {
        use gpui_kit::base::{
            Slider,
            slider::{SliderEvent, SliderIndicator, SliderState, SliderTrack, SliderValue},
        };
        let id = format!("background-{key}-slider");
        let first = !self.background_sliders.contains_key(&id);
        let slider = self
            .background_sliders
            .entry(id.clone())
            .or_insert_with(|| {
                cx.new(|_| {
                    SliderState::new()
                        .min(low as f32)
                        .max(high as f32)
                        .step(1.)
                        .default_value(value as f32)
                })
            })
            .clone();
        if first {
            self._subscriptions.push(cx.subscribe_in(
                &slider,
                w,
                move |dialog, _, event: &SliderEvent, w, cx| {
                    let value = match event {
                        SliderEvent::Change(SliderValue::Single(value))
                        | SliderEvent::Release(SliderValue::Single(value)) => value.round() as i64,
                        SliderEvent::Change(_) | SliderEvent::Release(_) => return,
                    };
                    match event {
                        SliderEvent::Change(_) => {
                            dialog.preview_background_number(key, value, w, cx)
                        }
                        SliderEvent::Release(_) => dialog.commit_background(cx),
                    }
                },
            ));
        }
        if (slider.read(cx).value().end() - value as f32).abs() > f32::EPSILON {
            slider.update(cx, |slider, cx| slider.set_value(value as f32, w, cx));
        }
        let ratio = (value - low) as f32 / (high - low) as f32;
        let focus = self.popup_trigger_focus(&id, cx);
        Slider::new(&slider)
            .accessibility_label(match key {
                "opacity" => "Background opacity",
                "overlay" => "Background overlay",
                "blur" => "Background blur",
                "scale" => "Background scale",
                _ => "Background value",
            })
            .track_focus(&focus)
            .w(px(128.))
            .h(px(mac::FIELD_HEIGHT))
            .relative()
            .child(
                SliderTrack::new(&slider)
                    .size_full()
                    .relative()
                    .cursor_pointer()
                    .child(
                        SliderIndicator::new(&slider)
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(px((mac::FIELD_HEIGHT - 4.) / 2.))
                            .h(px(4.))
                            .rounded_full()
                            .bg(p.faint),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px((mac::FIELD_HEIGHT - 4.) / 2.))
                            .h(px(4.))
                            .rounded_full()
                            .bg(p.primary)
                            .w(px(128. * ratio)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px((128. * ratio - 8.).clamp(0., 112.)))
                            .top(px((mac::FIELD_HEIGHT - 16.) / 2.))
                            .size(px(16.))
                            .rounded_full()
                            .bg(p.primary)
                            .border_1()
                            .border_color(p.bg),
                    ),
            )
    }

    fn choose_background(&mut self, cx: &mut Context<Self>) {
        let expected_selection = theme::selection(&self.store.read(cx).settings).to_owned();
        let root = profile_root();
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.first() else { return };
            let path = path.clone();
            let result = cx
                .background_spawn(async move {
                    root.ok_or_else(|| anyhow::anyhow!("background_image_unreadable"))
                        .and_then(|root| import(&root, &path))
                })
                .await;
            let _ = this.update(cx, |dialog, cx| match result {
                Ok(record)
                    if theme::selection(&dialog.store.read(cx).settings) == expected_selection =>
                {
                    let settings = dialog.store.read(cx).settings.clone();
                    let mut layer = dialog
                        .editable_background_layer(&settings)
                        .unwrap_or_else(|| default_layer(&record.id));
                    layer["image"] = serde_json::json!(record.id);
                    dialog.stage_background(layer, cx);
                    dialog.commit_background(cx);
                }
                Ok(_) => {
                    dialog.issue = Some(
                        tr(
                            dialog.store.read(cx).zh(),
                            "主题已更改，请重新选择背景图片。",
                            "The theme changed. Choose the background picture again.",
                        )
                        .into(),
                    );
                    cx.notify();
                }
                Err(error) => {
                    dialog.issue = Some(if dialog.store.read(cx).zh() {
                        "无法读取背景图片，请选择 PNG、JPEG 或 WebP 文件。".into()
                    } else {
                        format!("Could not import the background picture: {error}")
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Applies an in-dialog layer preview only while it belongs to the same
    /// theme that opened the editor. A later theme switch can therefore never
    /// receive a stale backdrop from an in-flight slider gesture.
    pub(super) fn preview_background(&self, settings: &mut Settings) -> bool {
        let draft = &self.draft["backgroundEditor"];
        let Some(selection) = draft["selection"].as_str() else {
            return false;
        };
        if theme::selection(settings) != selection {
            return false;
        }
        let patch = &draft["patch"];
        if let Some(themes) = patch.get("customThemes") {
            settings.extra.insert("customThemes".into(), themes.clone());
        }
        if let Some(selection) = patch.get("themeSelection") {
            settings
                .extra
                .insert("themeSelection".into(), selection.clone());
        }
        true
    }

    pub(super) fn backgrounds(
        &mut self,
        zh: bool,
        _narrow: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let settings = self.store.read(cx).settings.clone();
        let layer = self.editable_background_layer(&settings);
        let image = layer
            .as_ref()
            .and_then(|layer| layer["image"].as_str())
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        let p = self.p;
        let tokens: mac::Tokens = p.into();
        let controls = div()
            .flex()
            .gap(px(8.))
            .child(
                mac::button(
                    "background-quick-choose",
                    tr(zh, "选择…", "Choose…"),
                    tokens,
                    mac::ButtonKind::Default,
                )
                .on_click(cx.listener(|dialog, _, _, cx| dialog.choose_background(cx))),
            )
            .when(image.is_some(), |buttons| {
                buttons.child(
                    mac::button(
                        "background-quick-remove",
                        tr(zh, "移除", "Remove"),
                        tokens,
                        mac::ButtonKind::Ghost,
                    )
                    .on_click(cx.listener(|dialog, _, _, cx| {
                        let patch = dialog.background_patch(None, cx);
                        dialog.appearance_patch(patch, cx);
                    })),
                )
            });
        let mut group = mac::group(tokens)
            .id("settings-anchor-background-picture")
            .anchor_scroll(Some(self.scroll_anchor("settings-background-picture")))
            .child(
                mac::group_row()
                    .child(labels(
                        tr(zh, "背景图片", "Background picture"),
                        tr(
                            zh,
                            "图片会随当前主题保存。",
                            "The picture is saved with the current theme.",
                        ),
                        p,
                    ))
                    .child(controls),
            );
        let Some(layer) = layer else {
            return div().child(group);
        };
        if let Some(image) = image
            .as_deref()
            .and_then(|id| preview_image(id, layer_number(&layer, "blur", 0)))
        {
            let fit = match layer["fit"].as_str().unwrap_or("cover") {
                "contain" => ObjectFit::Contain,
                _ => ObjectFit::Cover,
            };
            group = group.child(mac::inset_separator(tokens)).child(
                mac::group_row()
                    .child(labels(
                        tr(zh, "预览", "Preview"),
                        tr(
                            zh,
                            "按当前适配、焦点、透明度、遮罩、模糊和缩放显示。",
                            "Shows the current fit, focus, opacity, overlay, blur, and scale.",
                        ),
                        p,
                    ))
                    .child(
                        div()
                            .relative()
                            .w(px(160.))
                            .h(px(90.))
                            .overflow_hidden()
                            .border_1()
                            .border_color(p.border)
                            .child(
                                img(image)
                                    .size_full()
                                    .object_fit(fit)
                                    .opacity(layer_number(&layer, "opacity", 100) as f32 / 100.),
                            )
                            .child(div().absolute().inset_0().bg(
                                p.bg.opacity(layer_number(&layer, "overlay", 0) as f32 / 100.),
                            )),
                    ),
            );
        }
        let fit = layer["fit"].as_str().unwrap_or("cover");
        let mut fit_options = div().flex().gap(px(6.));
        for (value, cn, en) in [
            ("cover", "填充", "Fill"),
            ("contain", "完整", "Fit"),
            ("tile", "平铺", "Tile"),
        ] {
            fit_options = fit_options.child(
                mac::button(
                    format!("background-fit-{value}"),
                    tr(zh, cn, en),
                    tokens,
                    if fit == value {
                        mac::ButtonKind::Default
                    } else {
                        mac::ButtonKind::Ghost
                    },
                )
                .on_click(cx.listener(move |dialog, _, _, cx| {
                    let settings = dialog.store.read(cx).settings.clone();
                    let mut next = dialog.editable_background_layer(&settings).unwrap();
                    next["fit"] = serde_json::json!(value);
                    dialog.stage_background(next, cx);
                    dialog.commit_background(cx);
                })),
            );
        }
        group = group.child(mac::inset_separator(tokens)).child(
            mac::group_row()
                .child(labels(tr(zh, "适配", "Fit"), "", p))
                .child(fit_options),
        );
        let mut focus = div().flex().flex_col().gap(px(3.));
        for y in [0, 50, 100] {
            let mut row = div().flex().gap(px(3.));
            for x in [0, 50, 100] {
                let selected = layer_number(&layer, "focusX", 50) == x
                    && layer_number(&layer, "focusY", 50) == y;
                let position = match (x, y) {
                    (0, 0) => tr(zh, "左上", "top left"),
                    (50, 0) => tr(zh, "上", "top"),
                    (100, 0) => tr(zh, "右上", "top right"),
                    (0, 50) => tr(zh, "左", "left"),
                    (50, 50) => tr(zh, "居中", "center"),
                    (100, 50) => tr(zh, "右", "right"),
                    (0, 100) => tr(zh, "左下", "bottom left"),
                    (50, 100) => tr(zh, "下", "bottom"),
                    (100, 100) => tr(zh, "右下", "bottom right"),
                    _ => unreachable!(),
                };
                // A 3×3 map of the window: the chosen cell is filled with the accent.
                row = row.child(
                    mac::button(
                        format!("background-focus-{x}-{y}"),
                        "",
                        tokens,
                        mac::ButtonKind::Default,
                    )
                    .w(px(26.))
                    .h(px(18.))
                    .min_w(px(26.))
                    .px_0()
                    .when(selected, |cell| cell.bg(p.primary).border_color(p.primary))
                    .aria_selected(selected)
                    .aria_label(format!("{} {position}", tr(zh, "焦点", "Focus")))
                    .on_click(cx.listener(move |dialog, _, _, cx| {
                        let settings = dialog.store.read(cx).settings.clone();
                        let mut next = dialog.editable_background_layer(&settings).unwrap();
                        next["focusX"] = serde_json::json!(x);
                        next["focusY"] = serde_json::json!(y);
                        dialog.stage_background(next, cx);
                        dialog.commit_background(cx);
                    })),
                );
            }
            focus = focus.child(row);
        }
        group = group.child(mac::inset_separator(tokens)).child(
            mac::group_row()
                .child(labels(
                    tr(zh, "焦点", "Focus"),
                    tr(
                        zh,
                        "选择画面在窗口中的位置。",
                        "Choose the picture position in the window.",
                    ),
                    p,
                ))
                .child(focus),
        );
        let values = [
            ("opacity", "不透明度", "Opacity", 0, 100, ""),
            ("overlay", "遮罩", "Overlay", 0, 100, ""),
            ("blur", "模糊", "Blur", 0, 40, ""),
            ("scale", "缩放", "Scale", 50, 200, "%"),
        ];
        for (key, cn, en, low, high, suffix) in values {
            let value =
                layer_number(&layer, key, if key == "scale" { 100 } else { 0 }).clamp(low, high);
            let input = self.background_number_input(key, value, low, high, w, cx);
            let controls = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(self.background_slider(key, value, low, high, p, w, cx))
                .child(
                    mac::field(tokens).w(px(72.)).h(px(28.)).child(
                        Input::new(&input)
                            .appearance(false)
                            .accessibility_id(format!("background-{key}-value"))
                            .aria_label(format!("{en} {low}–{high}{suffix}")),
                    ),
                );
            group = group.child(mac::inset_separator(tokens)).child(
                mac::group_row()
                    .child(labels(tr(zh, cn, en), format!("{low}–{high}{suffix}"), p))
                    .child(controls),
            );
        }
        div().child(group)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        folder, import, import_webp, list, load, manifest_path, read_stored, remove_if_unreferenced,
    };
    use image::ImageFormat;
    use serde_json::Value;
    use std::{fs, io::Cursor};

    #[test]
    fn imports_a_bounded_webp_and_deduplicates_by_stored_bytes() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source.png");
        image::DynamicImage::new_rgb8(4, 3).save(&source).unwrap();
        let first = import(root.path(), &source).unwrap();
        let second = import(root.path(), &source).unwrap();
        assert_eq!(first.id.len(), 64);
        assert_eq!(first.id, second.id);
        assert_eq!(load(root.path()).unwrap().images.len(), 1);
        assert!(
            folder(root.path())
                .join(format!("{}.webp", first.id))
                .is_file()
        );
    }

    #[test]
    fn main_manifest_fields_survive_a_native_import() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(folder(root.path())).unwrap();
        fs::write(manifest_path(root.path()), br#"{"version":1,"images":[{"id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","name":"main","width":4,"height":3,"bytes":8,"importedAt":"2026-11-01T00:00:00.000Z","stats":{"dark":[[1,2,3]],"bright":[[4,5,6]]},"variants":{"8":{"width":4,"height":3,"stats":{"dark":[],"bright":[]}}}}]}"#).unwrap();
        let source = root.path().join("source.png");
        image::DynamicImage::new_rgb8(2, 2).save(&source).unwrap();
        import(root.path(), &source).unwrap();
        let saved: Value =
            serde_json::from_slice(&fs::read(manifest_path(root.path())).unwrap()).unwrap();
        assert_eq!(saved["images"][0]["importedAt"], "2026-11-01T00:00:00.000Z");
        assert_eq!(
            saved["images"][0]["stats"]["dark"][0],
            serde_json::json!([1, 2, 3])
        );
        assert!(saved["images"][0]["variants"]["8"].is_object());
    }

    #[test]
    fn simultaneous_distinct_imports_keep_both_manifest_records() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("first.png");
        let second = root.path().join("second.png");
        image::DynamicImage::new_rgb8(2, 2).save(&first).unwrap();
        image::DynamicImage::new_rgb8(3, 2).save(&second).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| import(root.path(), &first).unwrap());
            scope.spawn(|| import(root.path(), &second).unwrap());
        });
        assert_eq!(load(root.path()).unwrap().images.len(), 2);
    }

    #[test]
    fn packed_webp_validates_its_digest_and_rolls_back_only_the_new_picture() {
        let root = tempfile::tempdir().unwrap();
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(4, 3)
            .write_to(&mut bytes, ImageFormat::WebP)
            .unwrap();
        let bytes = bytes.into_inner();
        let stored = import_webp(root.path(), "paper", &bytes).unwrap();
        assert!(stored.created);
        assert_eq!(read_stored(root.path(), &stored.record.id).unwrap(), bytes);
        assert!(
            !import_webp(root.path(), "another name", &bytes)
                .unwrap()
                .created
        );
        assert!(!remove_if_unreferenced(root.path(), &stored.record.id, || true).unwrap());
        assert!(remove_if_unreferenced(root.path(), &stored.record.id, || false).unwrap());
        assert!(list(root.path()).unwrap().is_empty());
        assert!(import_webp(root.path(), "bad", b"not webp").is_err());
    }
}
