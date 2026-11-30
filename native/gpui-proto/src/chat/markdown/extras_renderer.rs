//! Image cache and single-consumer render queue. Only a disk miss can start WebView2.

use std::{
    collections::VecDeque,
    fs,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures::channel::oneshot;
use gpui_kit::RenderImage;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

#[cfg(windows)]
#[path = "extras_webview.rs"]
mod webview;

pub(super) const MAX_SOURCE: usize = 64 * 1024;
const MAX_IMAGE_EDGE: u32 = 4096;
const MAX_IMAGE_PIXELS: u32 = 8 * 1024 * 1024;
const MAX_PNG: usize = 16 * 1024 * 1024;
const MAX_SVG: usize = 4 * 1024 * 1024;
const MAX_RECORD: usize = MAX_PNG + MAX_SVG + 1024;
const DISK_BYTES: u64 = 96 * 1024 * 1024;
const DISK_ENTRIES: usize = 320;
const MEMORY_BYTES: usize = 32 * 1024 * 1024;
const MEMORY_ENTRIES: usize = 128;
const QUEUE_DEPTH: usize = 32;
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const RENDER_TIMEOUT: Duration = Duration::from_secs(12);
// Change the schema revision when capture, styling or sanitization changes.
const VERSION: &str = "11/katex-0.19.0/mermaid-12.1.0/dompurify-3.4.15";

pub(super) type Key = [u8; 32];
pub(super) type Outcome = Result<Arc<Asset>, Failure>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Kind {
    InlineMath,
    DisplayMath,
    Mermaid,
}

#[derive(Clone, Serialize)]
pub(super) struct Colors {
    pub soft: String,
    pub text: String,
    pub border: String,
    pub muted: String,
    pub surface: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Request {
    pub kind: Kind,
    pub source: Arc<str>,
    pub colors: Colors,
    pub font: String,
    pub font_size: f32,
    pub scale: f32,
}

impl Request {
    pub fn key(&self) -> Key {
        let mut digest = Sha256::new();
        digest.update(VERSION);
        serde_json::to_writer(&mut digest, self).expect("hashing a render request is infallible");
        digest.finalize().into()
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(super) struct Metrics {
    pub width: f32,
    pub height: f32,
    pub depth: f32,
}

impl Metrics {
    fn valid(self) -> bool {
        self.width.is_finite()
            && self.height.is_finite()
            && self.depth.is_finite()
            && (0.01..=16384.).contains(&self.width)
            && (0.01..=16384.).contains(&self.height)
            && (0. ..=self.height).contains(&self.depth)
    }
}

pub(super) struct Asset {
    pub metrics: Metrics,
    pub image: Arc<RenderImage>,
    pub png: Vec<u8>,
    pub svg: Option<String>,
    cost: usize,
}

#[derive(Clone, Debug)]
pub(super) enum Failure {
    TooLarge,
    Busy,
    Timeout,
    Invalid(String),
    Unavailable(String),
}

impl Failure {
    pub(super) fn is_fatal(&self) -> bool {
        matches!(self, Self::Timeout | Self::Unavailable(_))
    }
}

fn decode(metrics: Metrics, png: Vec<u8>, svg: Option<String>) -> Option<Arc<Asset>> {
    if !metrics.valid() || png.len() > MAX_PNG || svg.as_ref().is_some_and(|s| s.len() > MAX_SVG) {
        return None;
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(&png), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_EDGE);
    limits.max_image_height = Some(MAX_IMAGE_EDGE);
    limits.max_alloc = Some(u64::from(MAX_IMAGE_PIXELS) * 4);
    reader.limits(limits);
    let mut rgba = reader.decode().ok()?.into_rgba8();
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    let cost = rgba.len() + png.len() + svg.as_ref().map_or(0, String::len);
    Some(Arc::new(Asset {
        metrics,
        image: Arc::new(RenderImage::new([image::Frame::new(rgba)])),
        png,
        svg,
        cost,
    }))
}

#[derive(Default)]
pub(super) struct MemoryCache {
    entries: VecDeque<(Key, Outcome)>,
    bytes: usize,
}

impl MemoryCache {
    pub fn get(&mut self, key: Key) -> Option<Outcome> {
        let index = self.entries.iter().position(|(entry, _)| *entry == key)?;
        let entry = self.entries.remove(index)?;
        let value = entry.1.clone();
        self.entries.push_back(entry);
        Some(value)
    }

    pub fn put(&mut self, key: Key, value: Outcome) {
        self.remove(key);
        self.bytes += cost(&value);
        self.entries.push_back((key, value));
        // Keep the newest item available to the requesting frame, even if it
        // alone exceeds the soft byte budget.
        while self.entries.len() > 1
            && (self.entries.len() > MEMORY_ENTRIES || self.bytes > MEMORY_BYTES)
        {
            self.bytes -= cost(&self.entries.pop_front().unwrap().1);
        }
    }

    pub fn remove(&mut self, key: Key) {
        if let Some(index) = self.entries.iter().position(|(entry, _)| *entry == key)
            && let Some((_, previous)) = self.entries.remove(index)
        {
            self.bytes -= cost(&previous);
        }
    }
}

fn cost(outcome: &Outcome) -> usize {
    outcome.as_ref().map_or(1024, |asset| asset.cost)
}

struct DiskCache(PathBuf);

impl DiskCache {
    fn file(&self, key: Key) -> PathBuf {
        let name: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
        self.0.join(name).with_extension("asset")
    }

    fn read(&self, key: Key) -> Option<Outcome> {
        use std::io::Read as _;
        let path = self.file(key);
        let mut file = fs::File::open(&path).ok()?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(MAX_RECORD as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        let asset = (|| {
            if bytes.len() > MAX_RECORD {
                return None;
            }
            if let Some(raw) = bytes.strip_prefix(b"invalid\n") {
                if raw.len() > 32 * 1024 {
                    return None;
                }
                return Some(Err(Failure::Invalid(serde_json::from_slice(raw).ok()?)));
            }
            let mut fields = bytes.splitn(3, |byte| *byte == b'\n');
            let metrics = serde_json::from_slice(fields.next()?).ok()?;
            let svg_len: usize = std::str::from_utf8(fields.next()?).ok()?.parse().ok()?;
            let (svg, png) = fields.next()?.split_at_checked(svg_len)?;
            let svg = if svg.is_empty() {
                None
            } else {
                Some(std::str::from_utf8(svg).ok()?.to_owned())
            };
            decode(metrics, png.to_vec(), svg).map(Ok)
        })();
        drop(file);
        if asset.is_some() {
            if let Ok(file) = fs::OpenOptions::new().write(true).open(&path) {
                let _ = file.set_modified(SystemTime::now());
            }
        } else {
            let _ = fs::remove_file(path);
        }
        asset
    }

    fn write(&self, key: Key, result: &Outcome) -> anyhow::Result<()> {
        if !matches!(result, Ok(_) | Err(Failure::Invalid(_))) {
            return Ok(());
        }
        fs::create_dir_all(&self.0)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.0)?;
        match result {
            Ok(asset) => {
                serde_json::to_writer(&mut file, &asset.metrics)?;
                let svg = asset.svg.as_deref().unwrap_or_default();
                write!(file, "\n{}\n", svg.len())?;
                file.write_all(svg.as_bytes())?;
                file.write_all(&asset.png)?;
            }
            Err(Failure::Invalid(detail)) => {
                file.write_all(b"invalid\n")?;
                serde_json::to_writer(&mut file, detail)?;
            }
            Err(_) => unreachable!("uncacheable results were filtered above"),
        }
        file.persist(self.file(key))?;
        self.trim();
        Ok(())
    }

    fn trim(&self) {
        let Ok(directory) = fs::read_dir(&self.0) else {
            return;
        };
        let mut files: Vec<_> = directory
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "asset"))
            .filter_map(|entry| {
                let metadata = entry.metadata().ok()?;
                metadata.is_file().then(|| {
                    (
                        metadata.modified().unwrap_or(UNIX_EPOCH),
                        metadata.len(),
                        entry.path(),
                    )
                })
            })
            .collect();
        let mut bytes = 0u64;
        files.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        for (index, (_, len, path)) in files.into_iter().enumerate() {
            bytes = bytes.saturating_add(len);
            if index >= DISK_ENTRIES || bytes > DISK_BYTES {
                let _ = fs::remove_file(path);
            }
        }
    }
}

pub(super) fn qa_log(event: &str, detail: &str) {
    if let Some(path) = std::env::var_os("THREADTERM_CHAT_RENDER_QA_LOG")
        && let Ok(mut log) = fs::OpenOptions::new().create(true).append(true).open(path)
    {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let _ = writeln!(log, "{} {event} {detail}", now.as_millis());
    }
}

struct Job {
    key: Key,
    request: Request,
    reply: oneshot::Sender<Outcome>,
}

pub(super) struct Queue(mpsc::SyncSender<Job>);

impl Queue {
    pub fn new(root: PathBuf) -> std::io::Result<Self> {
        let (send, receive) = mpsc::sync_channel(QUEUE_DEPTH);
        std::thread::Builder::new()
            .name("chat-image-renderer".into())
            .spawn(move || process(root, receive))?;
        Ok(Self(send))
    }

    pub fn submit(
        &self,
        key: Key,
        request: Request,
    ) -> Result<oneshot::Receiver<Outcome>, Failure> {
        if request.source.len() > MAX_SOURCE {
            return Err(Failure::TooLarge);
        }
        let (reply, result) = oneshot::channel();
        self.0
            .try_send(Job {
                key,
                request,
                reply,
            })
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => Failure::Busy,
                mpsc::TrySendError::Disconnected(_) => Failure::Unavailable("Queue closed".into()),
            })?;
        Ok(result)
    }
}

trait Renderer: Sized {
    fn start(root: &Path, deadline: std::time::Instant) -> Result<Self, Failure>;
    fn render(&mut self, request: &Request, deadline: std::time::Instant) -> Outcome;
}

fn process(root: PathBuf, receive: mpsc::Receiver<Job>) {
    #[cfg(windows)]
    run::<webview::WebViewRenderer>(root, receive, IDLE_TIMEOUT, RENDER_TIMEOUT);
    #[cfg(not(windows))]
    {
        let _ = root;
        for job in receive {
            let _ = job
                .reply
                .send(Err(Failure::Unavailable("WebView2 is required".into())));
        }
    }
}

fn run<R: Renderer>(
    root: PathBuf,
    receive: mpsc::Receiver<Job>,
    idle_timeout: Duration,
    render_timeout: Duration,
) {
    let cache = DiskCache(root.join("chat-renderer-cache"));
    let mut renderer: Option<R> = None;
    let mut last_request = std::time::Instant::now();
    loop {
        let job = if renderer.is_some() {
            let remaining = idle_timeout.saturating_sub(last_request.elapsed());
            if remaining.is_zero() {
                renderer = None;
                qa_log("webview", "close idle");
                continue;
            }
            match receive.recv_timeout(remaining) {
                Ok(job) => job,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        } else {
            let Ok(job) = receive.recv() else { return };
            job
        };
        last_request = std::time::Instant::now();
        if job.reply.is_canceled() {
            continue;
        }
        if let Some(cached) = cache.read(job.key) {
            qa_log(
                "cache",
                &format!("disk {}ms", last_request.elapsed().as_millis()),
            );
            let _ = job.reply.send(cached);
            continue;
        }
        let deadline = last_request + render_timeout;
        qa_log("render", &format!("start {:?}", job.request.kind));
        let result = (|| {
            if renderer.is_none() {
                qa_log("webview", "start");
                renderer = Some(R::start(&root, deadline)?);
            }
            renderer.as_mut().unwrap().render(&job.request, deadline)
        })();
        if result.as_ref().is_err_and(Failure::is_fatal) && renderer.take().is_some() {
            qa_log("webview", "close failure");
        }
        let _ = cache.write(job.key, &result);
        qa_log("render", if result.is_ok() { "done" } else { "error" });
        let _ = job.reply.send(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Instant,
    };

    fn request() -> Request {
        Request {
            kind: Kind::InlineMath,
            source: "a^2".into(),
            colors: Colors {
                soft: "white".into(),
                text: "black".into(),
                border: "gray".into(),
                muted: "gray".into(),
                surface: "white".into(),
            },
            font: "Segoe UI".into(),
            font_size: 13.5,
            scale: 1.,
        }
    }

    #[test]
    fn cache_key_partitions_kind_source_colors_font_size_and_scale() {
        let original = request();
        assert_eq!(original.key(), request().key());
        for changed in [
            Request {
                kind: Kind::DisplayMath,
                ..original.clone()
            },
            Request {
                source: "a^3".into(),
                ..original.clone()
            },
            Request {
                colors: Colors {
                    soft: "gray".into(),
                    ..original.colors.clone()
                },
                ..original.clone()
            },
            Request {
                font: "CJK".into(),
                ..original.clone()
            },
            Request {
                font_size: 15.,
                ..original.clone()
            },
            Request {
                scale: 2.,
                ..original.clone()
            },
        ] {
            assert_ne!(original.key(), changed.key());
        }
    }

    #[test]
    fn memory_keeps_recency_under_the_entry_limit() {
        let mut cache = MemoryCache::default();
        for id in 0..MEMORY_ENTRIES {
            cache.put([id as u8; 32], Err(Failure::TooLarge));
        }
        assert!(cache.get([0; 32]).is_some());
        cache.put([200; 32], Err(Failure::TooLarge));
        assert!(cache.get([0; 32]).is_some());
        assert!(cache.get([1; 32]).is_none());
    }

    #[test]
    fn retry_releases_the_failed_key_for_a_new_request() {
        let mut cache = MemoryCache::default();
        let key = request().key();
        cache.put(key, Err(Failure::Timeout));
        assert!(matches!(cache.get(key), Some(Err(Failure::Timeout))));
        cache.remove(key);
        assert!(cache.get(key).is_none());
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn an_asset_survives_reopening_the_disk_cache() {
        use image::ImageEncoder as _;
        let directory = tempfile::tempdir().unwrap();
        let metrics = Metrics {
            width: 1.,
            height: 1.,
            depth: 0.25,
        };
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[0, 32, 255, 255], 1, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        let asset = decode(metrics, png.clone(), Some("<svg/>".into())).unwrap();
        let key = request().key();
        DiskCache(directory.path().to_owned())
            .write(key, &Ok(asset))
            .unwrap();
        let restored = DiskCache(directory.path().to_owned())
            .read(key)
            .unwrap()
            .unwrap();
        assert_eq!(restored.png, png);
        assert_eq!(restored.metrics.depth, 0.25);
        assert_eq!(restored.svg.as_deref(), Some("<svg/>"));
    }

    #[test]
    fn only_deterministic_errors_survive_reopening_the_disk_cache() {
        let directory = tempfile::tempdir().unwrap();
        let key = request().key();
        let cache = DiskCache(directory.path().to_owned());
        cache.write(key, &Err(Failure::Timeout)).unwrap();
        assert!(cache.read(key).is_none());
        cache
            .write(key, &Err(Failure::Invalid("malformed formula".into())))
            .unwrap();
        assert!(matches!(
            DiskCache(directory.path().to_owned()).read(key),
            Some(Err(Failure::Invalid(detail))) if detail == "malformed formula"
        ));
    }

    static ENGINES: AtomicUsize = AtomicUsize::new(0);

    struct Mock(usize);
    impl Renderer for Mock {
        fn start(_: &Path, _: Instant) -> Result<Self, Failure> {
            Ok(Self(ENGINES.fetch_add(1, Ordering::Relaxed)))
        }
        fn render(&mut self, request: &Request, deadline: Instant) -> Outcome {
            if request.source.as_ref() == "hang" && self.0 == 0 {
                while let Some(time) = deadline.checked_duration_since(Instant::now()) {
                    std::thread::sleep(time);
                }
                Err(Failure::Timeout)
            } else {
                Err(Failure::Invalid(self.0.to_string()))
            }
        }
    }

    #[test]
    fn one_queue_reuses_the_engine_until_timeout_or_idle() {
        let root = tempfile::tempdir().unwrap();
        let (sender, receiver) = mpsc::sync_channel(4);
        let path = root.path().to_owned();
        let actor = std::thread::spawn(move || {
            run::<Mock>(
                path,
                receiver,
                Duration::from_millis(100),
                Duration::from_millis(20),
            )
        });
        let queue = Queue(sender);
        let submit = |source: &'static str| {
            let request = Request {
                source: source.into(),
                ..request()
            };
            queue.submit(request.key(), request).unwrap()
        };
        let first = submit("first");
        let second = submit("second");
        let hung = submit("hang");
        let after = submit("hang");
        let invalid = |reply| match futures::executor::block_on(reply) {
            Ok(Err(Failure::Invalid(message))) => message,
            _ => panic!("expected fixture parse error"),
        };
        assert_eq!(invalid(first), invalid(second));
        assert!(matches!(
            futures::executor::block_on(hung),
            Ok(Err(Failure::Timeout))
        ));
        let after = invalid(after);
        assert_eq!(ENGINES.load(Ordering::Relaxed), 2);
        std::thread::sleep(Duration::from_millis(200));
        assert_ne!(after, invalid(submit("after idle")));
        drop(queue);
        actor.join().unwrap();
    }
}
