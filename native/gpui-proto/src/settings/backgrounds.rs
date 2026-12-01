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
};

static MANIFEST_MUTATION: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) const MAX_SOURCE_BYTES: u64 = 40 * 1024 * 1024;
const MAX_STORED_BYTES: usize = 16 * 1024 * 1024;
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
        .or_else(|| std::env::var_os("APPDATA").map(|appdata| PathBuf::from(appdata).join("ThreadTerm")))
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
