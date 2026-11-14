//! Explicit, verified installation of the large navigation tools.
//!
//! This module deliberately has no knowledge of project roots.  Every archive URL,
//! hash and output location is owned by ThreadTerm, so a workspace cannot turn an
//! install click into an executable command or write outside the tool store.

use anyhow::{anyhow, Context as _, Result};
use flate2::read::GzDecoder;
use reqwest::Client;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const MAX_ARCHIVE_BYTES: u64 = 750 * 1024 * 1024;
const MAX_FILES: usize = 20_000;
const MAX_EXPANDED_BYTES: u64 = 2 * 1024 * 1024 * 1024;

struct InstallStaging(PathBuf);
impl Drop for InstallStaging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const RUST_VERSION: &str = "2026-11-02";
const RUST_SHA256: &str = "5450a3735c601f047dc9ca46a01add55c4ac7ef450ae5e710d249a26d65f5632";
const RUST_URL: &str = "https://github.com/rust-lang/rust-analyzer/releases/download/2026-11-02/rust-analyzer-x86_64-pc-windows-msvc.zip";
const JRE_VERSION: &str = "21.0.13+9";
// Gradle's import model requires compiler modules even without compiling a project.
// The JDK archive supplies a private runtime and compiler; no system JDK is needed.
const JRE_SHA256: &str = "a4dbaa05fca4bd89d84584e58c459bd732efebb1722af80ab13c6516832004f9";
const JRE_URL: &str = "https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13%2B9/OpenJDK21U-jdk_x64_windows_hotspot_21.0.13_9.zip";
const JDTLS_VERSION: &str = "1.58.0";
const JDTLS_SHA256: &str = "2a5bbe55ec91b4325392050dc422cead3220a2459b3766be35e1fff45b4a50d9";
const JDTLS_URL: &str = "https://download.eclipse.org/jdtls/milestones/1.58.0/jdt-language-server-1.58.0-202604151538.tar.gz";
const LOMBOK_VERSION: &str = "1.18.48";
const LOMBOK_SHA256: &str = "85477a4655ebb2c074a9099cfb749be454449fee564d4282610df1b85f7c508b";
const LOMBOK_URL: &str =
    "https://repo1.maven.org/maven2/org/projectlombok/lombok/1.18.48/lombok-1.18.48.jar";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ManagedTool {
    Rust,
    Java,
    Jdtls,
    Lombok,
}

impl ManagedTool {
    pub(super) fn parse(value: &str) -> Option<Self> {
        match value {
            "rust" => Some(Self::Rust),
            "java" => Some(Self::Java),
            "jdtls" => Some(Self::Jdtls),
            _ => None,
        }
    }
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Rust => "rust-analyzer",
            Self::Java => "temurin-java",
            Self::Jdtls => "jdtls",
            Self::Lombok => "lombok",
        }
    }
    fn version(self) -> &'static str {
        match self {
            Self::Rust => RUST_VERSION,
            Self::Java => JRE_VERSION,
            Self::Jdtls => JDTLS_VERSION,
            Self::Lombok => LOMBOK_VERSION,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct InstallProgress {
    pub stage: &'static str,
    pub completed: u64,
    pub total: Option<u64>,
}

#[derive(Clone, Debug)]
pub(super) struct InstallReport {
    pub tool: ManagedTool,
    pub path: PathBuf,
    pub source: &'static str,
}

/// Resolve only a completed, pinned install.  Callers still validate the returned
/// executable/directory before launch so an interrupted or manually altered store
/// can never become executable merely by existing.
pub(super) fn managed_path(data_dir: &Path, tool: ManagedTool) -> Option<PathBuf> {
    let _ = data_dir; // Tool installs are intentionally machine-local, never portable runtime state.
    let root = install_root().ok()?.join(tool.id()).join(tool.version());
    let path = match tool {
        ManagedTool::Rust => root.join("rust-analyzer.exe"),
        ManagedTool::Java => root.join("bin").join("java.exe"),
        ManagedTool::Jdtls => root,
        ManagedTool::Lombok => root.join("lombok.jar"),
    };
    path.exists().then_some(path)
}

pub(super) fn managed_lombok_path(data_dir: &Path) -> Option<PathBuf> {
    managed_path(data_dir, ManagedTool::Lombok)
}

pub(super) fn remove(data_dir: &Path, tool: ManagedTool) -> Result<()> {
    let _ = data_dir;
    let root = install_root()?;
    let tools: &[ManagedTool] = match tool {
        ManagedTool::Java | ManagedTool::Jdtls => {
            &[ManagedTool::Java, ManagedTool::Jdtls, ManagedTool::Lombok]
        }
        _ => std::slice::from_ref(&tool),
    };
    for tool in tools {
        let path = root.join(tool.id());
        if path.exists() {
            fs::remove_dir_all(&path).with_context(|| format!("removing {}", path.display()))?;
        }
    }
    Ok(())
}

/// Install one pinned tool. `archives` is empty for HTTPS downloads; Java requires
/// three entries (JRE, JDT LS, Lombok), in any order. Offline files undergo the same
/// size and SHA-256 checks as downloads.
pub(super) fn install(
    data_dir: &Path,
    tool: ManagedTool,
    archives: &[PathBuf],
    cancelled: &AtomicBool,
    progress: impl Fn(InstallProgress),
) -> Result<Vec<InstallReport>> {
    match tool {
        ManagedTool::Rust => install_components(
            data_dir,
            &[component(ManagedTool::Rust)],
            archives,
            cancelled,
            &progress,
        ),
        ManagedTool::Java | ManagedTool::Jdtls => install_components(
            data_dir,
            &[
                component(ManagedTool::Java),
                component(ManagedTool::Jdtls),
                component(ManagedTool::Lombok),
            ],
            archives,
            cancelled,
            &progress,
        ),
        ManagedTool::Lombok => install_components(
            data_dir,
            &[component(ManagedTool::Lombok)],
            archives,
            cancelled,
            &progress,
        ),
    }
}

struct ComponentSpec {
    tool: ManagedTool,
    url: &'static str,
    file_name: &'static str,
    sha256: &'static str,
    format: ArchiveFormat,
}
#[derive(Clone, Copy)]
enum ArchiveFormat {
    GzipFile,
    Zip,
    TarGz,
    RawFile,
}
fn component(tool: ManagedTool) -> ComponentSpec {
    match tool {
        ManagedTool::Rust => ComponentSpec {
            tool,
            url: RUST_URL,
            file_name: "rust-analyzer-x86_64-pc-windows-msvc.zip",
            sha256: RUST_SHA256,
            format: ArchiveFormat::Zip,
        },
        ManagedTool::Java => ComponentSpec {
            tool,
            url: JRE_URL,
            file_name: "OpenJDK21U-jdk_x64_windows_hotspot_21.0.13_9.zip",
            sha256: JRE_SHA256,
            format: ArchiveFormat::Zip,
        },
        ManagedTool::Jdtls => ComponentSpec {
            tool,
            url: JDTLS_URL,
            file_name: "jdt-language-server-1.58.0-202604151538.tar.gz",
            sha256: JDTLS_SHA256,
            format: ArchiveFormat::TarGz,
        },
        ManagedTool::Lombok => ComponentSpec {
            tool,
            url: LOMBOK_URL,
            file_name: "lombok-1.18.48.jar",
            sha256: LOMBOK_SHA256,
            format: ArchiveFormat::RawFile,
        },
    }
}

fn install_components(
    data_dir: &Path,
    components: &[ComponentSpec],
    archives: &[PathBuf],
    cancelled: &AtomicBool,
    progress: &impl Fn(InstallProgress),
) -> Result<Vec<InstallReport>> {
    if !archives.is_empty() && archives.len() != components.len() {
        return Err(anyhow!(
            "navigation_invalid_params: select every archive for the selected tool"
        ));
    }
    let offline = (!archives.is_empty())
        .then(|| match_archives(components, archives, cancelled))
        .transpose()?;
    let _ = data_dir;
    let store = install_root()?;
    fs::create_dir_all(&store).context("creating language-tool store")?;
    let temporary = store.join(format!(".install-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&temporary).context("creating private language-tool staging directory")?;
    let _staging = InstallStaging(temporary.clone());
    let result = (|| {
        let mut prepared = Vec::with_capacity(components.len());
        // Verify and unpack every component before changing a live version. This keeps a
        // failed JDT LS download from leaving a new private JRE behind.
        for (index, spec) in components.iter().enumerate() {
            check_cancelled(cancelled)?;
            progress(InstallProgress {
                stage: "downloading",
                completed: 0,
                total: None,
            });
            let archive = temporary.join(format!("{index}.archive"));
            let source = match offline.as_ref().and_then(|archives| archives.get(index)) {
                Some(path) => {
                    copy_checked(path, &archive, spec.sha256, cancelled, progress)?;
                    "file"
                }
                None => {
                    download_checked(
                        &download_url(spec),
                        &archive,
                        spec.sha256,
                        cancelled,
                        progress,
                    )?;
                    "download"
                }
            };
            progress(InstallProgress {
                stage: "extracting",
                completed: 0,
                total: None,
            });
            let extracted = temporary.join(format!("{index}.extract"));
            fs::create_dir(&extracted)?;
            extract(&archive, &extracted, spec.format, cancelled)?;
            validate_contents(spec.tool, &extracted)?;
            prepared.push((spec, extracted, source));
        }
        let mut reports = Vec::with_capacity(components.len());
        for (spec, extracted, source) in prepared {
            check_cancelled(cancelled)?;
            let final_root = install_root()?
                .join(spec.tool.id())
                .join(spec.tool.version());
            activate(spec.tool, &extracted, &final_root)?;
            reports.push(InstallReport {
                tool: spec.tool,
                path: managed_path(data_dir, spec.tool).expect("validated install exists"),
                source,
            });
        }
        progress(InstallProgress {
            stage: "complete",
            completed: 1,
            total: Some(1),
        });
        Ok(reports)
    })();
    let _ = fs::remove_dir_all(&temporary);
    result
}

/// Native multi-file pickers do not preserve a useful order. Match an offline
/// selection by its pinned digest, rejecting duplicate and unrelated files.
fn match_archives(
    components: &[ComponentSpec],
    archives: &[PathBuf],
    cancelled: &AtomicBool,
) -> Result<Vec<PathBuf>> {
    let mut remaining = archives.to_vec();
    let mut ordered = Vec::with_capacity(components.len());
    for component in components {
        let mut match_index = None;
        for (index, archive) in remaining.iter().enumerate() {
            if archive_digest(archive, cancelled)? == component.sha256 {
                if match_index.replace(index).is_some() {
                    return Err(anyhow!(
                        "navigation_invalid_params: duplicate offline archive"
                    ));
                }
            }
        }
        let Some(index) = match_index else {
            return Err(anyhow!(
                "navigation_invalid_params: selected files do not match the pinned tool archives"
            ));
        };
        ordered.push(remaining.remove(index));
    }
    if !remaining.is_empty() {
        return Err(anyhow!(
            "navigation_invalid_params: selected files do not match the pinned tool archives"
        ));
    }
    Ok(ordered)
}

fn archive_digest(path: &Path, cancelled: &AtomicBool) -> Result<String> {
    let metadata = fs::metadata(path)
        .with_context(|| format!("reading offline archive {}", path.display()))?;
    if !metadata.is_file() || metadata.len() > MAX_ARCHIVE_BYTES {
        return Err(anyhow!(
            "navigation_invalid_params: offline archive must be a file up to 750 MiB"
        ));
    }
    let mut input = File::open(path)?;
    let mut hash = Sha256::new();
    let mut bytes = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        check_cancelled(cancelled)?;
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        bytes += count as u64;
        if bytes > MAX_ARCHIVE_BYTES {
            return Err(anyhow!(
                "navigation_invalid_params: offline archive is too large"
            ));
        }
        hash.update(&buffer[..count]);
    }
    Ok(hex::encode(hash.finalize()))
}

fn install_root() -> Result<PathBuf> {
    let local_app_data = std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("navigation_install_failed: LOCALAPPDATA is unavailable"))?;
    install_root_for(&local_app_data)
}

fn download_url(spec: &ComponentSpec) -> String {
    if cfg!(debug_assertions) {
        if let Some(base) = std::env::var_os("THREADTERM_QA_LANGUAGE_TOOLS_URL") {
            if let Some(url) = qa_url(base.to_string_lossy().as_ref(), spec.file_name) {
                return url;
            }
        }
    }
    spec.url.to_owned()
}

/// QA-only local fixture routing. It accepts a literal loopback HTTP endpoint
/// and nothing else, so release builds and user environment variables cannot
/// redirect pinned production downloads.
fn qa_url(base: &str, file_name: &str) -> Option<String> {
    let mut base = reqwest::Url::parse(base).ok()?;
    if base.scheme() != "http"
        || base.host_str() != Some("127.0.0.1")
        || base.port().is_none()
        || base.query().is_some()
        || base.fragment().is_some()
    {
        return None;
    }
    if !base.path().ends_with('/') {
        base.set_path(&format!("{}/", base.path()));
    }
    base.join(file_name).ok().map(|url| url.into())
}

fn install_root_for(local_app_data: &Path) -> Result<PathBuf> {
    if !local_app_data.is_absolute() {
        return Err(anyhow!(
            "navigation_install_failed: LOCALAPPDATA must be absolute"
        ));
    }
    Ok(local_app_data.join("ThreadTermV3").join("language-tools"))
}

fn download_checked(
    url: &str,
    output: &Path,
    expected: &str,
    cancelled: &AtomicBool,
    progress: &impl Fn(InstallProgress),
) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(download_checked_async(
        url, output, expected, cancelled, progress,
    ))
}

async fn download_checked_async(
    url: &str,
    output: &Path,
    expected: &str,
    cancelled: &AtomicBool,
    progress: &impl Fn(InstallProgress),
) -> Result<()> {
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(10 * 60))
        .build()?;
    let request = client.get(url).send();
    tokio::pin!(request);
    let mut response = loop {
        tokio::select! {
            result = &mut request => break result.with_context(|| format!("downloading {url}"))?.error_for_status()?,
            _ = tokio::time::sleep(Duration::from_millis(50)) => check_cancelled(cancelled)?,
        }
    };
    let total = response.content_length();
    if total.is_some_and(|size| size > MAX_ARCHIVE_BYTES) {
        return Err(anyhow!("navigation_install_failed: archive is too large"));
    }
    let mut file = File::create(output)?;
    let mut hash = Sha256::new();
    let mut bytes = 0u64;
    loop {
        check_cancelled(cancelled)?;
        let chunk = response.chunk();
        tokio::pin!(chunk);
        let chunk = loop {
            tokio::select! {
                result = &mut chunk => break result?,
                _ = tokio::time::sleep(Duration::from_millis(50)) => check_cancelled(cancelled)?,
            }
        };
        let Some(chunk) = chunk else { break };
        bytes = bytes
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| anyhow!("navigation_install_failed: archive is too large"))?;
        if bytes > MAX_ARCHIVE_BYTES {
            return Err(anyhow!("navigation_install_failed: archive is too large"));
        }
        hash.update(&chunk);
        file.write_all(&chunk)?;
        progress(InstallProgress {
            stage: "downloading",
            completed: bytes,
            total,
        });
    }
    file.sync_all()?;
    if hex::encode(hash.finalize()) != expected {
        return Err(anyhow!(
            "navigation_install_failed: downloaded archive did not match its published SHA-256"
        ));
    }
    Ok(())
}

fn copy_checked(
    input: &Path,
    output: &Path,
    expected: &str,
    cancelled: &AtomicBool,
    progress: &impl Fn(InstallProgress),
) -> Result<()> {
    let metadata = fs::metadata(input)
        .with_context(|| format!("reading offline archive {}", input.display()))?;
    if !metadata.is_file() {
        return Err(anyhow!(
            "navigation_invalid_params: offline archive must be a file"
        ));
    }
    copy_reader_checked(
        &mut File::open(input)?,
        output,
        expected,
        Some(metadata.len()),
        cancelled,
        progress,
    )
}

fn copy_reader_checked(
    reader: &mut impl Read,
    output: &Path,
    expected: &str,
    total: Option<u64>,
    cancelled: &AtomicBool,
    progress: &impl Fn(InstallProgress),
) -> Result<()> {
    if total.is_some_and(|size| size > MAX_ARCHIVE_BYTES) {
        return Err(anyhow!("navigation_install_failed: archive is too large"));
    }
    let mut file = File::create(output)?;
    let mut hash = Sha256::new();
    let mut bytes = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        check_cancelled(cancelled)?;
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        bytes = bytes
            .checked_add(count as u64)
            .ok_or_else(|| anyhow!("navigation_install_failed: archive is too large"))?;
        if bytes > MAX_ARCHIVE_BYTES {
            return Err(anyhow!("navigation_install_failed: archive is too large"));
        }
        hash.update(&buffer[..count]);
        file.write_all(&buffer[..count])?;
        progress(InstallProgress {
            stage: "downloading",
            completed: bytes,
            total,
        });
    }
    file.sync_all()?;
    if hex::encode(hash.finalize()) != expected {
        return Err(anyhow!(
            "navigation_install_failed: downloaded archive did not match its published SHA-256"
        ));
    }
    Ok(())
}

fn extract(
    archive: &Path,
    destination: &Path,
    format: ArchiveFormat,
    cancelled: &AtomicBool,
) -> Result<()> {
    match format {
        ArchiveFormat::GzipFile => {
            let mut input = GzDecoder::new(File::open(archive)?);
            let output = destination.join("rust-analyzer.exe");
            copy_limited(&mut input, &output, cancelled)?;
        }
        ArchiveFormat::Zip => extract_zip(archive, destination, cancelled)?,
        ArchiveFormat::TarGz => extract_tar(archive, destination, cancelled)?,
        ArchiveFormat::RawFile => copy_limited(
            &mut File::open(archive)?,
            &destination.join("lombok.jar"),
            cancelled,
        )?,
    };
    Ok(())
}

fn extract_zip(archive: &Path, destination: &Path, cancelled: &AtomicBool) -> Result<()> {
    let mut zip = zip::ZipArchive::new(File::open(archive)?)?;
    let mut total = 0u64;
    if zip.len() > MAX_FILES {
        return Err(anyhow!(
            "navigation_install_failed: archive contains too many files"
        ));
    }
    for index in 0..zip.len() {
        check_cancelled(cancelled)?;
        let mut entry = zip.by_index(index)?;
        let Some(name) = entry.enclosed_name() else {
            return Err(anyhow!(
                "navigation_install_failed: archive path escapes its destination"
            ));
        };
        let target = destination.join(name);
        if entry.is_dir() {
            fs::create_dir_all(target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        total = total
            .checked_add(entry.size())
            .ok_or_else(|| anyhow!("navigation_install_failed: archive is too large"))?;
        if total > MAX_EXPANDED_BYTES {
            return Err(anyhow!("navigation_install_failed: archive is too large"));
        }
        copy_limited(&mut entry, &target, cancelled)?;
    }
    Ok(())
}

fn extract_tar(archive: &Path, destination: &Path, cancelled: &AtomicBool) -> Result<()> {
    let decoder = GzDecoder::new(File::open(archive)?);
    let mut archive = tar::Archive::new(decoder);
    let mut entries = archive.entries()?;
    let mut count = 0usize;
    let mut total = 0u64;
    while let Some(entry) = entries.next() {
        check_cancelled(cancelled)?;
        count += 1;
        if count > MAX_FILES {
            return Err(anyhow!(
                "navigation_install_failed: archive contains too many files"
            ));
        }
        let mut entry = entry?;
        if !(entry.header().entry_type().is_file() || entry.header().entry_type().is_dir()) {
            return Err(anyhow!(
                "navigation_install_failed: archive contains a link or special file"
            ));
        }
        let path = entry.path()?;
        safe_relative(&path)?;
        let target = destination.join(path.as_ref());
        if entry.header().entry_type().is_dir() {
            fs::create_dir_all(target)?;
            continue;
        }
        total = total
            .checked_add(entry.size())
            .ok_or_else(|| anyhow!("navigation_install_failed: archive is too large"))?;
        if total > MAX_EXPANDED_BYTES {
            return Err(anyhow!("navigation_install_failed: archive is too large"));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        copy_limited(&mut entry, &target, cancelled)?;
    }
    Ok(())
}

fn copy_limited(input: &mut impl Read, output: &Path, cancelled: &AtomicBool) -> Result<()> {
    let mut file = File::create(output)?;
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        check_cancelled(cancelled)?;
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_EXPANDED_BYTES {
            return Err(anyhow!("navigation_install_failed: archive is too large"));
        }
        file.write_all(&buffer[..n])?;
    }
    Ok(())
}
fn safe_relative(path: &Path) -> Result<()> {
    if path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        Err(anyhow!(
            "navigation_install_failed: archive path escapes its destination"
        ))
    } else {
        Ok(())
    }
}
fn check_cancelled(cancelled: &AtomicBool) -> Result<()> {
    if cancelled.load(Ordering::SeqCst) {
        Err(anyhow!("navigation_install_cancelled"))
    } else {
        Ok(())
    }
}
fn validate_contents(tool: ManagedTool, extracted: &Path) -> Result<()> {
    let found = match tool {
        ManagedTool::Rust => extracted.join("rust-analyzer.exe").is_file(),
        ManagedTool::Java => payload_root(tool, extracted).is_ok(),
        ManagedTool::Jdtls => {
            find_named(extracted, "plugins").is_some()
                && find_named(extracted, "config_win").is_some()
        }
        ManagedTool::Lombok => extracted.join("lombok.jar").is_file(),
    };
    found.then_some(()).ok_or_else(|| {
        anyhow!("navigation_install_failed: archive did not contain the expected tool")
    })
}
fn find_named(root: &Path, name: &str) -> Option<PathBuf> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        for entry in fs::read_dir(path).ok()?.flatten() {
            let path = entry.path();
            if path.file_name().is_some_and(|part| part == name) {
                return Some(path);
            }
            if entry.file_type().ok()?.is_dir() {
                pending.push(path);
            }
        }
    }
    None
}
fn activate(tool: ManagedTool, staged: &Path, target: &Path) -> Result<()> {
    let payload = payload_root(tool, staged)?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let backup = target.with_extension(format!("old-{}", uuid::Uuid::new_v4()));
    if target.exists() {
        fs::rename(target, &backup).context("preparing language-tool repair")?;
    }
    if let Err(error) = fs::rename(&payload, target) {
        if backup.exists() {
            let _ = fs::rename(&backup, target);
        }
        return Err(error).context("activating verified language tool");
    }
    if backup.exists() {
        let _ = fs::remove_dir_all(backup);
    }
    Ok(())
}

fn payload_root(tool: ManagedTool, staged: &Path) -> Result<PathBuf> {
    match tool {
        ManagedTool::Rust => find_payload(staged, |path| path.join("rust-analyzer.exe").is_file()),
        ManagedTool::Java => find_payload(staged, |path| {
            path.join("bin").join("java.exe").is_file()
                && path.join("bin").join("javac.exe").is_file()
        }),
        // The official Eclipse archive deliberately has plugins and config_* beside
        // each other at its root, so it is not a one-directory archive.
        ManagedTool::Jdtls
            if staged.join("plugins").is_dir() && staged.join("config_win").is_dir() =>
        {
            Ok(staged.to_path_buf())
        }
        ManagedTool::Jdtls => find_payload(staged, |path| {
            path.join("plugins").is_dir() && path.join("config_win").is_dir()
        }),
        ManagedTool::Lombok => find_payload(staged, |path| path.join("lombok.jar").is_file()),
    }
}

fn find_payload(root: &Path, predicate: impl Fn(&Path) -> bool) -> Result<PathBuf> {
    let mut matches = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        if predicate(&path) {
            matches.push(path);
            continue;
        }
        for entry in fs::read_dir(path)?.flatten() {
            if entry.file_type()?.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    if matches.len() == 1 {
        Ok(matches.remove(0))
    } else {
        Err(anyhow!(
            "navigation_install_failed: archive did not contain one expected tool root"
        ))
    }
}

/// The manager must run this in its own `SessionJob` and terminate that owned job
/// on cancellation.  We intentionally do not look up a `rustup` shim from PATH:
/// project-local shims are never allowed to run during navigation setup.
pub(super) fn trusted_rustup_command() -> Option<crate::providers::common::CommandSpec> {
    let home = std::env::var_os("USERPROFILE")?;
    let path = PathBuf::from(home)
        .join(".cargo")
        .join("bin")
        .join("rustup.exe");
    path.is_file()
        .then(|| {
            crate::providers::common::CommandSpec::from_path(
                path,
                vec![
                    "component".into(),
                    "add".into(),
                    "rust-analyzer".into(),
                    "rust-src".into(),
                ],
            )
            .ok()
        })
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pinned_sha256_is_a_complete_lowercase_digest() {
        for hash in [RUST_SHA256, JRE_SHA256, JDTLS_SHA256, LOMBOK_SHA256] {
            assert_eq!(hash.len(), 64, "invalid pinned SHA-256: {hash}");
            assert!(hash
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
        }
    }

    #[test]
    fn http_download_has_an_io_driver_and_verifies_streamed_bytes() {
        use std::net::TcpListener;
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/tool", server.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request).unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\ntool")
                .unwrap();
        });
        let temp = tempfile::tempdir().unwrap();
        let output = temp.path().join("archive");
        let expected = hex::encode(Sha256::digest(b"tool"));
        download_checked(&url, &output, &expected, &AtomicBool::new(false), &|_| {}).unwrap();
        worker.join().unwrap();
        assert_eq!(fs::read(output).unwrap(), b"tool");
    }

    #[test]
    fn staging_is_removed_even_when_a_worker_unwinds() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join(".install-fixture");
        fs::create_dir(&directory).unwrap();
        let result = std::panic::catch_unwind(|| {
            let _staging = InstallStaging(directory.clone());
            panic!("fixture");
        });
        assert!(result.is_err());
        assert!(!directory.exists());
    }

    #[test]
    fn rejects_absolute_and_parent_archive_names() {
        for path in [
            Path::new("../outside"),
            Path::new("C:\\outside"),
            Path::new("/outside"),
        ] {
            assert!(safe_relative(path).is_err(), "{}", path.display());
        }
        assert!(safe_relative(Path::new("server/plugins/a.jar")).is_ok());
    }

    #[test]
    fn hash_mismatch_is_rejected_before_activation() {
        let temp = tempfile::tempdir().unwrap();
        let output = temp.path().join("archive");
        let cancelled = AtomicBool::new(false);
        assert!(
            copy_reader_checked(&mut &b"wrong"[..], &output, "00", None, &cancelled, &|_| {})
                .is_err()
        );
        assert!(
            output.is_file(),
            "only install_components owns and removes the private staging directory"
        );
    }

    #[test]
    fn payload_requires_one_top_level_directory() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("one")).unwrap();
        fs::write(temp.path().join("one/rust-analyzer.exe"), "").unwrap();
        assert_eq!(
            payload_root(ManagedTool::Rust, temp.path()).unwrap(),
            temp.path().join("one")
        );
        fs::create_dir(temp.path().join("two")).unwrap();
        fs::write(temp.path().join("two/rust-analyzer.exe"), "").unwrap();
        assert!(payload_root(ManagedTool::Rust, temp.path()).is_err());
    }

    #[test]
    fn java_payload_requires_a_private_compiler_for_gradle_import() {
        let temp = tempfile::tempdir().unwrap();
        let payload = temp.path().join("jdk");
        fs::create_dir_all(payload.join("bin")).unwrap();
        fs::write(payload.join("bin/java.exe"), "fixture").unwrap();
        assert!(payload_root(ManagedTool::Java, temp.path()).is_err());
        assert!(validate_contents(ManagedTool::Java, temp.path()).is_err());
        fs::write(payload.join("bin/javac.exe"), "fixture").unwrap();
        assert_eq!(
            payload_root(ManagedTool::Java, temp.path()).unwrap(),
            payload
        );
        validate_contents(ManagedTool::Java, temp.path()).unwrap();
    }

    #[test]
    fn cancellation_is_distinct_and_never_starts_copying() {
        let cancelled = AtomicBool::new(true);
        assert!(check_cancelled(&cancelled)
            .unwrap_err()
            .to_string()
            .contains("cancelled"));
    }

    #[test]
    fn store_is_fixed_under_local_app_data() {
        assert_eq!(
            install_root_for(Path::new(r"C:\\Users\\Ada\\AppData\\Local")).unwrap(),
            PathBuf::from(r"C:\\Users\\Ada\\AppData\\Local\\ThreadTermV3\\language-tools")
        );
        assert!(install_root_for(Path::new("relative")).is_err());
    }

    #[test]
    fn qa_fixture_routing_accepts_only_literal_loopback_http() {
        assert_eq!(
            qa_url("http://127.0.0.1:8123/archives", "tool.gz").as_deref(),
            Some("http://127.0.0.1:8123/archives/tool.gz")
        );
        for invalid in [
            "https://127.0.0.1:8123/",
            "http://localhost:8123/",
            "http://10.0.0.1:8123/",
            "http://127.0.0.1/",
        ] {
            assert!(qa_url(invalid, "tool.gz").is_none(), "{invalid}");
        }
    }

    #[test]
    fn jdt_payload_accepts_its_multi_directory_root() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("plugins")).unwrap();
        fs::create_dir(temp.path().join("config_win")).unwrap();
        fs::create_dir(temp.path().join("config_linux")).unwrap();
        assert_eq!(
            payload_root(ManagedTool::Jdtls, temp.path()).unwrap(),
            temp.path()
        );
    }
}
