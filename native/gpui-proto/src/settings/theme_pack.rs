//! Main-compatible theme-pack import and export.
//!
//! Version 2 packs carry the selected custom themes plus content-addressed
//! WebP pictures.  A plain map and the old `{ name, colors }` form remain
//! readable.  Parsing is side-effect free so the settings page can show every
//! name clash and missing resource before it stores pictures or changes the
//! revisioned settings document.

use super::*;
use anyhow::{Context as _, Result, anyhow, ensure};
use base64::Engine as _;
use gpui_kit::component::input::{Textarea, TextareaState};
use serde_json::Map;
use sha2::{Digest as _, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::Path,
};

const PACK_VERSION: u64 = 2;
const MAX_PACK_IMAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_PACK_IMAGES: usize = 1000;
const IMAGE_ID_LEN: usize = 64;
const COLOR_ROLES: [&str; 6] = ["background", "surface", "text", "muted", "accent", "border"];
const OPTIONAL_COLOR_ROLES: [&str; 2] = ["sidebar", "editor"];
const BACKGROUND_REGIONS: [&str; 7] = [
    "window", "sidebar", "sidebar2", "chat", "editor", "terminal", "browser",
];

#[derive(Clone, Debug)]
struct PackImage {
    name: String,
    bytes: Vec<u8>,
}

#[derive(Clone, Debug)]
struct ParsedPack {
    version: u64,
    themes: Map<String, Value>,
    images: BTreeMap<String, PackImage>,
    missing: Vec<String>,
}

#[derive(Debug)]
struct ImportPlan {
    themes: Map<String, Value>,
    final_names: Vec<String>,
}

fn normalized_name(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty() && name.len() <= 64 && !name.chars().any(char::is_control))
        .then(|| name.to_owned())
}

fn valid_id(id: &str) -> bool {
    id.len() == IMAGE_ID_LEN
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn valid_theme_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn valid_color(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|color| theme::hex(color).is_some())
}

fn legacy_default(role: &str) -> String {
    let palette = Palette::light();
    let color = match role {
        "background" => palette.tabbar,
        "surface" => palette.bg,
        "text" => palette.text,
        "muted" => palette.muted,
        "accent" => palette.primary,
        "border" => palette.border,
        _ => unreachable!("known legacy theme role"),
    };
    format!("#{:06x}", crate::palette::packed(color))
}

fn inherited_border(source: &Map<String, Value>) -> Option<String> {
    let base = source
        .get("base")
        .and_then(Value::as_str)
        .and_then(theme::preset)?;
    let name = "Theme pack preview";
    let mut settings = threadterm_client::protocol::Settings::default();
    settings
        .extra
        .insert("customThemes".into(), json!({(name):source}));
    settings
        .extra
        .insert("themeSelection".into(), json!(format!("custom:{name}")));
    let palette = theme::resolve_theme(&settings, base.mode == "dark");
    Some(format!(
        "#{:06x}",
        crate::palette::packed(palette.bg.alpha(1.).blend(palette.border))
    ))
}

fn valid_layer(region: &str, value: &Value) -> bool {
    const KEYS: [&str; 8] = [
        "image", "opacity", "blur", "overlay", "fit", "focusX", "focusY", "scale",
    ];
    let Some(layer) = value.as_object() else {
        return false;
    };
    if layer.len() != KEYS.len() || !KEYS.iter().all(|key| layer.contains_key(*key)) {
        return false;
    }
    let integer = |key: &str, low: u64, high: u64| {
        layer
            .get(key)
            .and_then(Value::as_u64)
            .is_some_and(|value| (low..=high).contains(&value))
    };
    layer
        .get("image")
        .and_then(Value::as_str)
        .is_some_and(|id| (id == "inherit" && region != "window") || valid_id(id))
        && matches!(
            layer.get("fit").and_then(Value::as_str),
            Some("cover" | "contain" | "tile")
        )
        && integer("opacity", 0, 100)
        && integer("blur", 0, 40)
        && integer("overlay", 0, 100)
        && integer("focusX", 0, 100)
        && integer("focusY", 0, 100)
        && integer("scale", 50, 200)
}

/// Mirrors main's tolerant read path: palette errors reject the theme, while
/// malformed background regions are omitted so an old colour theme remains
/// useful. Unknown token keys are not allowed to reach the strict runtime gate.
fn sanitize_theme(value: &Value, legacy_defaults: bool) -> Result<Value> {
    let source = value
        .as_object()
        .ok_or_else(|| anyhow!("theme_pack_invalid_theme"))?;
    let mut result = Map::new();
    for role in COLOR_ROLES {
        if let Some(value) = source.get(role).filter(|value| valid_color(value)) {
            result.insert(role.into(), value.clone());
        } else if role == "border"
            && let Some(border) = inherited_border(source)
        {
            result.insert(role.into(), json!(border));
        } else if legacy_defaults {
            result.insert(role.into(), json!(legacy_default(role)));
        } else {
            return Err(anyhow!("theme_pack_invalid_theme: {role}"));
        }
    }
    for role in OPTIONAL_COLOR_ROLES {
        if let Some(value) = source.get(role) {
            ensure!(valid_color(value), "theme_pack_invalid_theme: {role}");
            result.insert(role.into(), value.clone());
        }
    }
    if let Some(base) = source.get("base") {
        ensure!(
            base.as_str().is_some_and(valid_theme_id),
            "theme_pack_invalid_theme: base"
        );
        result.insert("base".into(), base.clone());
    }
    if let Some(backgrounds) = source.get("backgrounds").and_then(Value::as_object) {
        let mut kept = Map::new();
        for (region, layer) in backgrounds {
            if BACKGROUND_REGIONS.contains(&region.as_str()) && valid_layer(region, layer) {
                kept.insert(region.clone(), layer.clone());
            }
        }
        if !kept.is_empty() {
            result.insert("backgrounds".into(), Value::Object(kept));
        }
    }
    Ok(Value::Object(result))
}

fn parse_theme_map(source: &Map<String, Value>, legacy_single: bool) -> Result<Map<String, Value>> {
    ensure!(!source.is_empty(), "theme_pack_empty");
    let mut themes = Map::new();
    for (raw_name, value) in source {
        let name = normalized_name(raw_name)
            .ok_or_else(|| anyhow!("theme_pack_invalid_theme: {raw_name}"))?;
        themes.insert(name, sanitize_theme(value, legacy_single)?);
    }
    Ok(themes)
}

fn decode_base64(text: &str) -> Result<Vec<u8>> {
    let max_encoded = MAX_IMAGE_BYTES.div_ceil(3) * 4;
    ensure!(
        !text.is_empty() && text.len() % 4 == 0 && text.len() <= max_encoded,
        "theme_pack_invalid_image"
    );
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .context("theme_pack_invalid_image")
}

fn referenced_images(themes: &Map<String, Value>) -> BTreeSet<String> {
    themes
        .values()
        .filter_map(|theme| theme.get("backgrounds")?.as_object())
        .flat_map(|regions| {
            regions.values().filter_map(|layer| {
                let id = layer.get("image")?.as_str()?;
                valid_id(id).then(|| id.to_owned())
            })
        })
        .collect()
}

fn parse_pack(text: &str) -> Result<ParsedPack> {
    let text = text.trim_start_matches('\u{feff}').trim();
    ensure!(!text.is_empty(), "theme_pack_unreadable");
    let value: Value = serde_json::from_str(text).context("theme_pack_unreadable")?;
    let root = value
        .as_object()
        .ok_or_else(|| anyhow!("theme_pack_unreadable"))?;
    if root.contains_key("threadtermThemePack") {
        ensure!(
            root.get("threadtermThemePack").and_then(Value::as_u64) == Some(PACK_VERSION),
            "theme_pack_unreadable"
        );
        let source = root
            .get("themes")
            .and_then(Value::as_object)
            .ok_or_else(|| anyhow!("theme_pack_unreadable"))?;
        let themes = parse_theme_map(source, false)?;
        let empty_images = Map::new();
        let raw_images = match root.get("images") {
            None => &empty_images,
            Some(Value::Object(images)) => images,
            _ => return Err(anyhow!("theme_pack_unreadable")),
        };
        ensure!(raw_images.len() <= MAX_PACK_IMAGES, "theme_pack_too_large");
        let mut images = BTreeMap::new();
        let mut total = 0usize;
        for (id, entry) in raw_images {
            ensure!(valid_id(id), "theme_pack_invalid_image: {id}");
            let entry = entry
                .as_object()
                .ok_or_else(|| anyhow!("theme_pack_invalid_image: {id}"))?;
            let encoded = entry
                .get("webp")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("theme_pack_invalid_image: {id}"))?;
            let bytes = decode_base64(encoded)?;
            ensure!(
                !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES,
                "theme_pack_invalid_image: {id}"
            );
            ensure!(
                format!("{:x}", Sha256::digest(&bytes)) == *id,
                "theme_pack_invalid_image: {id}"
            );
            total = total
                .checked_add(bytes.len())
                .ok_or_else(|| anyhow!("theme_pack_too_large"))?;
            ensure!(total <= MAX_PACK_IMAGE_BYTES, "theme_pack_too_large");
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .and_then(normalized_name)
                .unwrap_or_else(|| "background.webp".into());
            images.insert(id.clone(), PackImage { name, bytes });
        }
        let missing = referenced_images(&themes)
            .into_iter()
            .filter(|id| !images.contains_key(id))
            .collect();
        Ok(ParsedPack {
            version: PACK_VERSION,
            themes,
            images,
            missing,
        })
    } else if let Some(name) = root.get("name").and_then(Value::as_str) {
        let name =
            normalized_name(name).ok_or_else(|| anyhow!("theme_pack_invalid_theme: {name}"))?;
        let colors = root
            .get("colors")
            .and_then(Value::as_object)
            .unwrap_or(root);
        let mut themes = Map::new();
        themes.insert(name, sanitize_theme(&Value::Object(colors.clone()), true)?);
        Ok(ParsedPack {
            version: 1,
            themes,
            images: BTreeMap::new(),
            missing: Vec::new(),
        })
    } else {
        Ok(ParsedPack {
            version: 1,
            themes: parse_theme_map(root, false)?,
            images: BTreeMap::new(),
            missing: Vec::new(),
        })
    }
}

fn copy_name(name: &str, occupied: &BTreeSet<String>) -> String {
    (1..)
        .map(|number| {
            let suffix = if number == 1 {
                " (copy)".into()
            } else {
                format!(" (copy {number})")
            };
            let mut base = name.to_owned();
            while base.len() + suffix.len() > 64 {
                base.pop();
            }
            format!("{base}{suffix}")
        })
        .find(|candidate| !occupied.contains(candidate))
        .unwrap()
}

fn plan_import(
    existing: &Map<String, Value>,
    incoming: &Map<String, Value>,
    replace: &BTreeSet<String>,
) -> ImportPlan {
    let mut themes = existing.clone();
    let mut occupied: BTreeSet<String> = themes.keys().cloned().collect();
    let mut final_names = Vec::new();
    for (name, tokens) in incoming {
        let final_name = if !themes.contains_key(name) || replace.contains(name) {
            name.clone()
        } else {
            copy_name(name, &occupied)
        };
        themes.insert(final_name.clone(), tokens.clone());
        occupied.insert(final_name.clone());
        final_names.push(final_name);
    }
    ImportPlan {
        themes,
        final_names,
    }
}

fn selected_themes(all: &Map<String, Value>, selected: &BTreeSet<String>) -> Map<String, Value> {
    all.iter()
        .filter(|(name, _)| selected.contains(*name))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

fn strip_backgrounds(themes: &Map<String, Value>) -> Map<String, Value> {
    themes
        .iter()
        .map(|(name, theme)| {
            let mut theme = theme.clone();
            if let Some(tokens) = theme.as_object_mut() {
                tokens.remove("backgrounds");
            }
            (name.clone(), theme)
        })
        .collect()
}

fn build_export(
    root: &Path,
    themes: Map<String, Value>,
    include_images: bool,
) -> Result<(Value, Vec<String>)> {
    let themes = themes
        .iter()
        .map(|(name, theme)| Ok((name.clone(), sanitize_theme(theme, false)?)))
        .collect::<Result<Map<String, Value>>>()?;
    if !include_images {
        return Ok((Value::Object(strip_backgrounds(&themes)), Vec::new()));
    }
    let ids = referenced_images(&themes);
    if ids.is_empty() {
        return Ok((Value::Object(themes), Vec::new()));
    }
    let records: BTreeMap<_, _> = backgrounds::list(root)?
        .into_iter()
        .map(|record| (record.id.clone(), record))
        .collect();
    let mut images = Map::new();
    let mut missing = Vec::new();
    let mut total = 0usize;
    for id in ids {
        let Some(record) = records.get(&id) else {
            missing.push(id);
            continue;
        };
        let bytes = match backgrounds::read_stored(root, &id) {
            Ok(bytes) => bytes,
            Err(_) => {
                missing.push(id);
                continue;
            }
        };
        total = total
            .checked_add(bytes.len())
            .ok_or_else(|| anyhow!("theme_pack_too_large"))?;
        ensure!(total <= MAX_PACK_IMAGE_BYTES, "theme_pack_too_large");
        images.insert(id, json!({"name":record.name,"webp":base64::engine::general_purpose::STANDARD.encode(bytes)}));
    }
    let pack = if images.is_empty() {
        Value::Object(themes)
    } else {
        json!({"threadtermThemePack":PACK_VERSION,"themes":themes,"images":images})
    };
    Ok((pack, missing))
}

fn referenced_by_settings(settings: &threadterm_client::protocol::Settings) -> HashSet<String> {
    settings
        .extra
        .get("customThemes")
        .and_then(Value::as_object)
        .map(referenced_images)
        .unwrap_or_default()
        .into_iter()
        .collect()
}

fn cleanup_imported(root: &Path, added: &[String], referenced: &HashSet<String>) {
    for id in added {
        let _ = backgrounds::remove_if_unreferenced(root, id, || referenced.contains(id));
    }
}

fn pack_error_message(zh: bool, error: impl std::fmt::Display) -> String {
    let error = error.to_string();
    let message = if error.contains("theme_pack_too_large") {
        tr(
            zh,
            "主题包太大，无法导入。",
            "This theme pack is too large to import.",
        )
    } else if error.contains("theme_pack_invalid_image") {
        tr(
            zh,
            "主题包中有损坏的背景图片。",
            "This theme pack contains a corrupt background picture.",
        )
    } else if error.contains("theme_pack_invalid_theme") {
        tr(
            zh,
            "主题包中有无效主题。",
            "This theme pack contains an invalid theme.",
        )
    } else if error.contains("theme_pack_empty") {
        tr(
            zh,
            "主题包中没有可导入的主题。",
            "This theme pack has no themes to import.",
        )
    } else if error.contains("theme_pack_unreadable") {
        tr(zh, "无法读取此主题包。", "Could not read this theme pack.")
    } else {
        return error;
    };
    message.into()
}

fn preview_value(pack: &ParsedPack, existing: &Map<String, Value>) -> Value {
    let clashes: Vec<_> = pack
        .themes
        .keys()
        .filter(|name| existing.contains_key(*name))
        .cloned()
        .collect();
    json!({
        "version":pack.version,
        "names":pack.themes.keys().collect::<Vec<_>>(),
        "pictureCount":pack.images.len(),
        "missing":pack.missing,
        "clashes":clashes,
    })
}

fn dismiss_export(draft: &mut Value) -> bool {
    if draft["themePackExportOpen"] != true {
        return false;
    }
    draft["themePackExportOpen"] = json!(false);
    true
}

impl Dialog {
    fn begin_theme_pack_import(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let note = cx.new(|cx| TextareaState::new(w, cx).auto_grow(4, 10));
        self.notes.insert("theme-pack-json", note.clone());
        self.draft["themePackPreview"] = Value::Null;
        let window = w.window_handle();
        let pick = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = pick.await else {
                return;
            };
            let Some(path) = paths.first() else { return };
            let text = std::fs::read_to_string(path);
            let _ = window.update(cx, |_, w, cx| {
                let _ = this.update(cx, |settings, cx| match text {
                    Ok(text) => {
                        let _ = note.update(cx, |input, cx| input.set_value(text, w, cx));
                        settings.preview_theme_pack(cx);
                    }
                    Err(error) => {
                        settings.issue = Some(raw_issue(error));
                        cx.notify();
                    }
                });
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn close_theme_pack(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.notes.remove("theme-pack-json").is_none() {
            return self.close_theme_pack_export(w, cx);
        }
        self.draft["themePackPreview"] = Value::Null;
        self.popup_trigger_focus("theme-pack-import", cx)
            .focus(w, cx);
        cx.notify();
        true
    }

    fn close_theme_pack_export(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !dismiss_export(&mut self.draft) {
            return false;
        }
        self.popup_trigger_focus("theme-pack-export", cx).focus(w, cx);
        cx.notify();
        true
    }

    fn preview_theme_pack(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.notes.get("theme-pack-json") else {
            return;
        };
        let existing = self
            .store
            .read(cx)
            .settings
            .extra
            .get("customThemes")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        match parse_pack(note.read(cx).value().as_ref()) {
            Ok(pack) => {
                self.draft["themePackPreview"] = preview_value(&pack, &existing);
                self.draft["themePackReplace"] = json!({});
                self.issue = None;
            }
            Err(error) => {
                self.draft["themePackPreview"] = Value::Null;
                self.issue = Some(pack_error_message(self.store.read(cx).zh(), error));
            }
        }
        cx.notify();
    }

    fn apply_theme_pack(&mut self, cx: &mut Context<Self>) {
        if self.appearance_write_pending() {
            self.issue = Some(
                tr(
                    self.store.read(cx).zh(),
                    "请等待当前外观设置保存完成。",
                    "Wait for the current appearance setting to finish saving.",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let Some(note) = self.notes.get("theme-pack-json") else {
            return;
        };
        let text = note.read(cx).value().to_string();
        let replace: BTreeSet<String> = self.draft["themePackReplace"]
            .as_object()
            .into_iter()
            .flat_map(|map| map.iter())
            .filter(|(_, replace)| replace.as_bool() == Some(true))
            .map(|(name, _)| name.clone())
            .collect();
        let root = backgrounds::profile_root();
        let current = &self.store.read(cx).settings;
        let expected_revision = current.revision;
        let existing = current
            .extra
            .get("customThemes")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        self.busy.insert("theme-pack-apply");
        self.issue = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let pack = parse_pack(&text)?;
                    let root = if pack.images.is_empty() {
                        root.unwrap_or_default()
                    } else {
                        root.ok_or_else(|| {
                            anyhow!("theme_pack_unreadable: background store unavailable")
                        })?
                    };
                    let mut added = Vec::new();
                    let mut failed = None;
                    for (id, image) in &pack.images {
                        match backgrounds::import_webp(&root, &image.name, &image.bytes) {
                            Ok(stored) if stored.record.id == *id => {
                                if stored.created {
                                    added.push(id.clone());
                                }
                            }
                            Ok(_) => {
                                failed = Some(anyhow!("theme_pack_invalid_image: {id}"));
                                break;
                            }
                            Err(error) => {
                                failed =
                                    Some(error.context(format!("theme_pack_invalid_image: {id}")));
                                break;
                            }
                        }
                    }
                    Ok::<_, anyhow::Error>((root, pack, added, failed))
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok((root, _pack, added, Some(error))) => {
                        let store = s.store.clone();
                        cx.spawn(async move |this, cx| {
                            let fresh = store
                                .read_with(cx, |store, _| {
                                    store.request("runtime.snapshot", json!({}))
                                })
                                .await
                                .ok()
                                .and_then(|value| {
                                    serde_json::from_value::<threadterm_client::protocol::Settings>(
                                        value["settings"].clone(),
                                    )
                                    .ok()
                                });
                            let _ = this.update(cx, |s, cx| {
                                s.busy.remove("theme-pack-apply");
                                if let Some(fresh) = &fresh {
                                    let local = &s.store.read(cx).settings;
                                    let current = if local.revision > fresh.revision {
                                        local
                                    } else {
                                        fresh
                                    };
                                    cleanup_imported(
                                        &root,
                                        &added,
                                        &referenced_by_settings(current),
                                    );
                                }
                                s.issue = Some(pack_error_message(s.store.read(cx).zh(), error));
                                cx.notify();
                            });
                        })
                        .detach();
                    }
                    Ok((root, pack, added, None)) => {
                        let plan = plan_import(&existing, &pack.themes, &replace);
                        let request = s.store.read(cx).update_settings(
                            json!({"customThemes":plan.themes}),
                            expected_revision,
                        );
                        let store = s.store.clone();
                        cx.spawn(async move |this, cx| {
                            let saved = request.await;
                            let fresh = if saved.is_err() {
                                store
                                    .read_with(cx, |store, _| {
                                        store.request("runtime.snapshot", json!({}))
                                    })
                                    .await
                                    .ok()
                                    .and_then(|value| {
                                        serde_json::from_value::<
                                            threadterm_client::protocol::Settings,
                                        >(
                                            value["settings"].clone()
                                        )
                                        .ok()
                                    })
                            } else {
                                None
                            };
                            let _ = this.update(cx, |s, cx| {
                                s.busy.remove("theme-pack-apply");
                                match saved {
                                    Ok(value) => {
                                        if let Ok(settings) = serde_json::from_value::<
                                            threadterm_client::protocol::Settings,
                                        >(
                                            value.clone()
                                        ) {
                                            let _ = s.store.update(cx, |store, cx| {
                                                if settings.revision >= store.settings.revision {
                                                    store.settings = settings;
                                                    cx.emit(StoreEvent::Changed);
                                                }
                                            });
                                        }
                                        s.revision =
                                            value["revision"].as_i64().unwrap_or(s.revision);
                                        s.notes.remove("theme-pack-json");
                                        s.draft["themePackPreview"] = Value::Null;
                                        let zh = s.store.read(cx).zh();
                                        let names = plan.final_names.join(", ");
                                        s.issue = None;
                                        s.status = Some(if zh { format!("已导入：{names}") } else { format!("Imported: {names}") });
                                    }
                                    Err(error) => {
                                        if let Some(fresh) = &fresh {
                                            let local = &s.store.read(cx).settings;
                                            let current = if local.revision > fresh.revision {
                                                local
                                            } else {
                                                fresh
                                            };
                                            cleanup_imported(
                                                &root,
                                                &added,
                                                &referenced_by_settings(current),
                                            );
                                        }
                                        s.issue = Some(raw_issue(error));
                                        if let Some(settings) = fresh {
                                            let _ = s.store.update(cx, |store, cx| {
                                                if settings.revision >= store.settings.revision {
                                                    store.settings = settings;
                                                    cx.emit(StoreEvent::Changed);
                                                }
                                            });
                                        } else {
                                            s.store.update(cx, |store, cx| store.reload(false, cx));
                                        }
                                    }
                                }
                                cx.notify();
                            });
                        })
                        .detach();
                    }
                    Err(error) => {
                        s.busy.remove("theme-pack-apply");
                        s.issue = Some(pack_error_message(s.store.read(cx).zh(), error));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn export_theme_pack(&mut self, cx: &mut Context<Self>) {
        let all = self
            .store
            .read(cx)
            .settings
            .extra
            .get("customThemes")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut selected: BTreeSet<String> = self.draft["themePackExportSelected"]
            .as_object()
            .into_iter()
            .flat_map(|map| map.iter())
            .filter(|(_, selected)| selected.as_bool() == Some(true))
            .map(|(name, _)| name.clone())
            .collect();
        if selected.is_empty() {
            if let Some(current) = theme::selection(&self.store.read(cx).settings)
                .strip_prefix("custom:")
                .filter(|name| all.contains_key(*name))
            {
                selected.insert(current.to_owned());
            }
        }
        if selected.is_empty() {
            return;
        }
        let themes = selected_themes(&all, &selected);
        let include = self.draft["themePackIncludeImages"]
            .as_bool()
            .unwrap_or_else(|| !referenced_images(&themes).is_empty());
        let root = backgrounds::profile_root();
        let pick =
            cx.prompt_for_new_path(std::path::Path::new("."), Some("threadterm-themes.json"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = pick.await else {
                return;
            };
            let result = cx
                .background_spawn(async move {
                    let (pack, missing) = if let Some(root) = root {
                        build_export(&root, themes, include)?
                    } else {
                        (Value::Object(strip_backgrounds(&themes)), Vec::new())
                    };
                    let mut temp =
                        tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
                    serde_json::to_writer_pretty(&mut temp, &pack)?;
                    temp.persist(&path).map_err(|error| error.error)?;
                    Ok::<_, anyhow::Error>((path, missing))
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                let zh = s.store.read(cx).zh();
                match result {
                    Ok((path, missing)) if missing.is_empty() => s.saved_to(&path, cx),
                    Ok((path, missing)) => {
                        let path = crate::shell::menus::display_path(&path.display().to_string());
                        s.status = Some(if zh {
                            format!("已保存到 {path}，{} 张图片缺失，未包含在内。", missing.len())
                        } else {
                            format!("Saved to {path}; {} missing picture(s) left out.", missing.len())
                        });
                    }
                    Err(error) => s.issue = Some(pack_error_message(zh, error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn theme_packs(
        &mut self,
        zh: bool,
        narrow: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.p;
        let t: mac::Tokens = p.into();
        let import_focus = self.popup_trigger_focus("theme-pack-import", cx);
        let export_focus = self.popup_trigger_focus("theme-pack-export", cx);
        let themes = self
            .store
            .read(cx)
            .settings
            .extra
            .get("customThemes")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let current = theme::selection(&self.store.read(cx).settings)
            .strip_prefix("custom:")
            .map(str::to_owned);
        let export_open = self.draft["themePackExportOpen"] == true;
        if self.draft["themePackExportSelected"].is_null() {
            let default = current
                .filter(|name| themes.contains_key(name))
                .or_else(|| themes.keys().next().cloned());
            self.draft["themePackExportSelected"] =
                default.map_or_else(|| json!({}), |name| json!({(name):true}));
            let selected = selected_themes(
                &themes,
                &self.draft["themePackExportSelected"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .cloned()
                    .collect(),
            );
            self.draft["themePackIncludeImages"] = json!(!referenced_images(&selected).is_empty());
            self.draft["themePackIncludeTouched"] = json!(false);
        }
        let mut group = mac::group(t).child(mac::group_row().when(narrow, |row| row.flex_col().items_start()).child(labels(
            tr(zh, "主题包", "Theme packs"),
            tr(zh, "导入前预览重名和缺失图片；导出可选择多个自定义主题。", "Preview name clashes and missing pictures before import; export one or more custom themes."),
            p,
        )).child(div().flex().gap(px(8.)).child(
            mac::button("theme-pack-import", tr(zh, "导入…", "Import…"), t, mac::ButtonKind::Default)
                .min_w(px(76.))
                .on_click(cx.listener(|s, _, w, cx| s.begin_theme_pack_import(w, cx)))
                .track_focus(&import_focus),
        ).child(
            mac::button("theme-pack-export", tr(zh, "导出…", "Export…"), t, mac::ButtonKind::Default)
                .min_w(px(76.))
                .track_focus(&export_focus)
                .when(themes.is_empty(), |button| button.opacity(0.45).tab_stop(false))
                .aria_expanded(export_open)
                .when(!themes.is_empty(), |button| button.on_click(cx.listener(move |s, _, _, cx| {
                    s.draft["themePackExportOpen"] = json!(!export_open);
                    cx.notify();
                }))),
        )));

        // The selection only shows while exporting: a page of 导出此主题 switches is noise the rest of the time.
        if !themes.is_empty() && export_open {
            group = group.child(divider(p));
            for name in themes.keys() {
                let name_for_click = name.clone();
                let references_picture = themes
                    .get(name)
                    .and_then(|theme| theme.get("backgrounds"))
                    .is_some();
                let selected = self.draft["themePackExportSelected"][name].as_bool() == Some(true);
                group = group.child(
                    mac::group_row()
                        .child(labels(
                            name.clone(),
                            tr(zh, "导出此主题", "Include in export"),
                            p,
                        ))
                        .child(
                            toggle(
                                format!("theme-pack-select-{name}"),
                                name.clone(),
                                selected,
                                p,
                            )
                            .on_click(cx.listener(
                                move |s, _, _, cx| {
                                    s.draft["themePackExportSelected"][&name_for_click] =
                                        json!(!selected);
                                    if !selected
                                        && references_picture
                                        && s.draft["themePackIncludeTouched"].as_bool()
                                            != Some(true)
                                    {
                                        s.draft["themePackIncludeImages"] = json!(true);
                                    }
                                    cx.notify();
                                },
                            )),
                        ),
                );
            }
            let include = self.draft["themePackIncludeImages"]
                .as_bool()
                .unwrap_or(true);
            group = group.child(
                mac::group_row()
                    .child(labels(
                        tr(zh, "包含背景图", "Include background pictures"),
                        tr(
                            zh,
                            "只打包所选主题引用的图片。",
                            "Only pictures referenced by selected themes are packed.",
                        ),
                        p,
                    ))
                    .child(
                        toggle(
                            "theme-pack-include-images",
                            tr(zh, "包含背景图", "Include background pictures"),
                            include,
                            p,
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.draft["themePackIncludeImages"] = json!(!include);
                            s.draft["themePackIncludeTouched"] = json!(true);
                            cx.notify();
                        })),
                    ),
            );
            group = group.child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .px(px(16.))
                    .pb(px(12.))
                    .child(
                        mac::button("theme-pack-export-cancel", tr(zh, "取消", "Cancel"), t, mac::ButtonKind::Default)
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.close_theme_pack_export(w, cx);
                            })),
                    )
                    .child(
                        mac::button("theme-pack-export-save", tr(zh, "导出", "Export"), t, mac::ButtonKind::Primary)
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.draft["themePackExportOpen"] = json!(false);
                                s.export_theme_pack(cx);
                            })),
                    ),
            );
        }

        if let Some(note) = self.notes.get("theme-pack-json").cloned() {
            let import_note = note.clone();
            let window = w.window_handle();
            let import_controls = div()
                .flex()
                .gap(px(8.))
                .child(
                    mac::button(
                        "theme-pack-read",
                        tr(zh, "从文件读取", "Read file"),
                        t,
                        mac::ButtonKind::Default,
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let pick = cx.prompt_for_paths(PathPromptOptions {
                            files: true,
                            directories: false,
                            multiple: false,
                            prompt: None,
                        });
                        let note = import_note.clone();
                        cx.spawn(async move |this, cx| {
                            if let Ok(Ok(Some(paths))) = pick.await
                                && let Some(path) = paths.first()
                            {
                                let text = std::fs::read_to_string(path);
                                let _ = window.update(cx, |_, w, cx| {
                                    let _ = this.update(cx, |settings, cx| match text {
                                        Ok(text) => {
                                            let _ = note.update(cx, |input, cx| {
                                                input.set_value(text, w, cx)
                                            });
                                        }
                                        Err(error) => {
                                            settings.issue = Some(raw_issue(error));
                                            cx.notify();
                                        }
                                    });
                                });
                            }
                        })
                        .detach();
                    })),
                )
                .child(
                    mac::button(
                        "theme-pack-preview",
                        tr(zh, "预览导入", "Preview import"),
                        t,
                        mac::ButtonKind::Default,
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.preview_theme_pack(cx))),
                );
            // Plain children of a group get the 16 px sides of its rows themselves.
            group = group.child(divider(p)).child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .px(px(16.))
                    .py(px(10.))
                    .child(Textarea::new(&note).accessibility_id("theme-pack-json"))
                    .child(import_controls),
            );
            let preview = self.draft["themePackPreview"].clone();
            if preview.is_object() {
                group = group.child(div().px(px(16.)).child(hint(
                    format!(
                        "{} {} · {} {} · {} {}",
                        preview["names"].as_array().map_or(0, Vec::len),
                        tr(zh, "个主题", "theme(s)"),
                        preview["pictureCount"].as_u64().unwrap_or(0),
                        tr(zh, "张图片", "picture(s)"),
                        preview["missing"].as_array().map_or(0, Vec::len),
                        tr(zh, "项资源缺失", "missing resource(s)"),
                    ),
                    p,
                )));
                if let Some(missing) = preview["missing"].as_array()
                    && !missing.is_empty()
                {
                    let ids = missing
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|id| id.chars().take(12).collect::<String>())
                        .collect::<Vec<_>>()
                        .join(", ");
                    group = group.child(div().px(px(16.)).child(hint(
                        format!("{}: {ids}", tr(zh, "缺失图片", "Missing pictures")),
                        p,
                    )));
                }
                for name in preview["clashes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    let key = name.to_owned();
                    let replace = self.draft["themePackReplace"][name].as_bool() == Some(true);
                    group = group.child(
                        mac::group_row()
                            .child(labels(
                                name.to_owned(),
                                tr(zh, "检测到同名主题", "Theme name already exists"),
                                p,
                            ))
                            .child(
                                mac::button(
                                    format!("theme-pack-clash-{name}"),
                                    if replace {
                                        tr(zh, "替换", "Replace")
                                    } else {
                                        tr(zh, "另存副本", "Save a copy")
                                    },
                                    t,
                                    mac::ButtonKind::Default,
                                )
                                .on_click(cx.listener(
                                    move |s, _, _, cx| {
                                        s.draft["themePackReplace"][&key] = json!(!replace);
                                        cx.notify();
                                    },
                                )),
                            ),
                    );
                }
                group = group.child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .px(px(16.))
                        .pb(px(12.))
                        .child(
                            mac::button(
                                "theme-pack-cancel",
                                tr(zh, "取消", "Cancel"),
                                t,
                                mac::ButtonKind::Default,
                            )
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.close_theme_pack(w, cx);
                            })),
                        )
                        .child(
                            mac::button(
                                "theme-pack-apply",
                                tr(zh, "导入", "Import"),
                                t,
                                mac::ButtonKind::Primary,
                            )
                            .when(
                                self.busy.contains("theme-pack-apply")
                                    || self.appearance_write_pending(),
                                |button| button.opacity(0.45).tab_stop(false),
                            )
                            .when(
                                !self.busy.contains("theme-pack-apply")
                                    && !self.appearance_write_pending(),
                                |button| {
                                    button
                                        .on_click(cx.listener(|s, _, _, cx| s.apply_theme_pack(cx)))
                                },
                            ),
                        ),
                );
            }
        }
        self.indexed_card("settings-theme-packs", group)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        backgrounds, build_export, cleanup_imported, dismiss_export, legacy_default, parse_pack,
        plan_import, theme,
    };
    use base64::Engine as _;
    use serde_json::{Map, Value, json};
    use sha2::{Digest as _, Sha256};
    use std::collections::{BTreeSet, HashSet};

    #[test]
    fn export_dismissal_consumes_only_an_open_export() {
        let mut draft = json!({"themePackExportOpen": true, "themePackIncludeImages": true});
        assert!(dismiss_export(&mut draft));
        assert!(!dismiss_export(&mut draft));
        assert_eq!(draft["themePackIncludeImages"], true);
    }

    fn color(digit: char) -> String {
        format!("#{}", digit.to_string().repeat(6))
    }

    fn palette() -> Value {
        json!({
            "background": color('1'),
            "surface": color('2'),
            "text": color('e'),
            "muted": color('a'),
            "accent": color('3'),
            "border": color('4'),
        })
    }

    #[test]
    fn reads_v2_pictures_and_old_colour_formats() {
        let bytes = b"not-yet-validated-webp";
        let id = format!("{:x}", Sha256::digest(bytes));
        let mut theme = palette();
        theme["backgrounds"] = json!({"window":{"image":id,"opacity":100,"blur":0,"overlay":0,"fit":"cover","focusX":50,"focusY":50,"scale":100}});
        let pack = json!({"threadtermThemePack":2,"themes":{"Ocean":theme},"images":{(id.clone()):{"name":"ocean.webp","webp":base64::engine::general_purpose::STANDARD.encode(bytes)}}});
        let parsed = parse_pack(&pack.to_string()).unwrap();
        assert_eq!(parsed.version, 2);
        assert_eq!(parsed.images[&id].bytes, bytes);
        assert!(parsed.missing.is_empty());

        let legacy =
            parse_pack(&json!({"name":"Ocean","colors":{"accent":color('3')}}).to_string())
                .unwrap();
        assert_eq!(legacy.themes["Ocean"]["accent"], color('3'));
        assert_eq!(legacy.themes["Ocean"]["surface"], legacy_default("surface"));
        assert_eq!(
            parse_pack(&json!({"Ocean":palette()}).to_string())
                .unwrap()
                .version,
            1
        );
    }

    #[test]
    fn reports_missing_and_rejects_corrupt_image_metadata_before_storage() {
        let id = "a".repeat(64);
        let mut theme = palette();
        theme["backgrounds"] = json!({"window":{"image":id,"opacity":100,"blur":0,"overlay":0,"fit":"cover","focusX":50,"focusY":50,"scale":100}});
        let missing = parse_pack(
            &json!({"threadtermThemePack":2,"themes":{"Ocean":theme},"images":{}}).to_string(),
        )
        .unwrap();
        assert_eq!(missing.missing, vec![id.clone()]);
        let corrupt = json!({"threadtermThemePack":2,"themes":{"Ocean":palette()},"images":{(id):{"name":"bad.webp","webp":"not base64"}}});
        assert!(
            parse_pack(&corrupt.to_string())
                .unwrap_err()
                .to_string()
                .contains("theme_pack_invalid_image")
        );

        let corrupt_bytes = b"this has a valid digest but is not WebP";
        let corrupt_id = format!("{:x}", Sha256::digest(corrupt_bytes));
        let pack = json!({
            "threadtermThemePack":2,
            "themes":{"Ocean":palette()},
            "images":{(corrupt_id.clone()):{
                "name":"bad.webp",
                "webp":base64::engine::general_purpose::STANDARD.encode(corrupt_bytes),
            }},
        });
        let parsed = parse_pack(&pack.to_string()).unwrap();
        let root = tempfile::tempdir().unwrap();
        assert!(
            backgrounds::import_webp(
                root.path(),
                &parsed.images[&corrupt_id].name,
                &parsed.images[&corrupt_id].bytes,
            )
            .is_err()
        );
    }

    #[test]
    fn inherited_native_border_is_projected_for_main_compatibility() {
        let mut theme = palette();
        theme.as_object_mut().unwrap().remove("border");
        theme["base"] = json!("threadterm-light");
        let parsed = parse_pack(&json!({"Ocean":theme.clone()}).to_string()).unwrap();
        assert!(
            parsed.themes["Ocean"]["border"]
                .as_str()
                .and_then(theme::hex)
                .is_some()
        );

        let root = tempfile::tempdir().unwrap();
        let themes = json!({"Ocean":theme}).as_object().unwrap().clone();
        let (export, _) = build_export(root.path(), themes, false).unwrap();
        assert!(
            export["Ocean"]["border"]
                .as_str()
                .and_then(theme::hex)
                .is_some()
        );
    }

    #[test]
    fn clashes_save_copies_by_default_and_replace_only_when_explicit() {
        let existing = json!({"Ocean":palette()}).as_object().unwrap().clone();
        let incoming = json!({"Ocean":{
            "background":color('1'),
            "surface":color('2'),
            "text":color('e'),
            "muted":color('a'),
            "accent":color('3'),
            "border":color('4'),
        }})
        .as_object()
        .unwrap()
        .clone();
        let copied = plan_import(&existing, &incoming, &BTreeSet::new());
        assert_eq!(copied.final_names, ["Ocean (copy)"]);
        assert_eq!(copied.themes["Ocean"], existing["Ocean"]);
        let replaced = plan_import(
            &existing,
            &incoming,
            &["Ocean".to_owned()].into_iter().collect(),
        );
        assert_eq!(replaced.final_names, ["Ocean"]);
        assert_eq!(replaced.themes["Ocean"], incoming["Ocean"]);
    }

    #[test]
    fn colour_only_export_removes_dangling_backgrounds() {
        let mut themes = Map::new();
        let mut theme = palette();
        theme["backgrounds"] = json!({"window":{"image":"a".repeat(64),"opacity":100,"blur":0,"overlay":0,"fit":"cover","focusX":50,"focusY":50,"scale":100}});
        themes.insert("Ocean".into(), theme);
        let root = tempfile::tempdir().unwrap();
        let (export, missing) = build_export(root.path(), themes, false).unwrap();
        assert!(export["Ocean"].get("backgrounds").is_none());
        assert!(missing.is_empty());
    }

    #[test]
    fn v2_export_round_trips_main_picture_shape() {
        use image::{DynamicImage, ImageFormat};
        use std::io::Cursor;

        let root = tempfile::tempdir().unwrap();
        let mut output = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(3, 2)
            .write_to(&mut output, ImageFormat::WebP)
            .unwrap();
        let stored = backgrounds::import_webp(root.path(), "ocean.webp", output.get_ref()).unwrap();
        let mut theme = palette();
        theme["backgrounds"] = json!({"window":{"image":stored.record.id,"opacity":100,"blur":0,"overlay":0,"fit":"cover","focusX":50,"focusY":50,"scale":100}});
        let themes = json!({"Ocean":theme}).as_object().unwrap().clone();
        let (export, missing) = build_export(root.path(), themes.clone(), true).unwrap();
        assert_eq!(export["threadtermThemePack"], 2);
        assert!(missing.is_empty());
        let parsed = parse_pack(&export.to_string()).unwrap();
        assert_eq!(parsed.themes, themes);
        assert_eq!(parsed.images[&stored.record.id].bytes, output.into_inner());
    }

    #[test]
    fn failed_import_cleanup_preserves_pictures_referenced_by_concurrent_theme_change() {
        use image::{DynamicImage, ImageFormat};
        use std::io::Cursor;

        let root = tempfile::tempdir().unwrap();
        let mut first = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(2, 2)
            .write_to(&mut first, ImageFormat::WebP)
            .unwrap();
        let mut second = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(3, 2)
            .write_to(&mut second, ImageFormat::WebP)
            .unwrap();
        let keep = backgrounds::import_webp(root.path(), "keep.webp", first.get_ref()).unwrap();
        let remove =
            backgrounds::import_webp(root.path(), "remove.webp", second.get_ref()).unwrap();
        let added = vec![keep.record.id.clone(), remove.record.id.clone()];
        let latest_references: HashSet<String> = [keep.record.id.clone()].into_iter().collect();
        cleanup_imported(root.path(), &added, &latest_references);
        let remaining: HashSet<String> = backgrounds::list(root.path())
            .unwrap()
            .into_iter()
            .map(|image| image.id)
            .collect();
        assert!(remaining.contains(&keep.record.id));
        assert!(!remaining.contains(&remove.record.id));
    }
}
