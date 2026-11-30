//! A private STA and offscreen, nonactivating HWND own the renderer. The only document
//! and its subresources are served directly from this executable.

use std::{
    cell::Cell,
    ffi::OsStr,
    io::Cursor,
    os::windows::ffi::OsStrExt as _,
    path::Path,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

use anyhow::{Context as _, anyhow, ensure};
use image::ImageEncoder as _;
use resvg::{tiny_skia, usvg};
use serde::Deserialize;
use webview2_com::{
    CapturePreviewCompletedHandler, CoTaskMemPWSTR, CoreWebView2CustomSchemeRegistration,
    CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, Microsoft::Web::WebView2::Win32::*,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, ProcessFailedEventHandler,
    WebMessageReceivedEventHandler, WebResourceRequestedEventHandler,
};
use webview2_windows::{
    Win32::{
        Foundation::{E_OUTOFMEMORY, HGLOBAL, HWND, RECT},
        System::{
            Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream},
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize, IStream},
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
        },
        UI::Shell::SHCreateMemStream,
    },
    core::{Interface as _, PCWSTR, PWSTR, w},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetSystemMetrics, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, TranslateMessage, WS_DISABLED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    WS_VISIBLE,
};

use super::{
    Failure, Kind, MAX_IMAGE_EDGE, MAX_IMAGE_PIXELS, MAX_PNG, MAX_SVG, Metrics, Outcome, Renderer,
    Request, decode, qa_log,
};

include!(concat!(env!("OUT_DIR"), "/chat_renderer_assets.rs"));

const SCHEME: &str = "threadterm-renderer";
const ALLOWED_ORIGIN: &str = "threadterm-renderer://local";
const ORIGIN: &str = "threadterm-renderer://local/";
const ENTRY: &str = "threadterm-renderer://local/index.html";
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
    img-src data:; font-src 'self'; connect-src 'none'; frame-src 'none'; worker-src 'none'; \
    object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

pub(super) struct WebViewRenderer {
    controller: Controller,
    page: ICoreWebView2,
    messages: Receiver<Event>,
    next_id: u64,
    fonts: Option<Arc<usvg::fontdb::Database>>,
    _host: Host,
    _apartment: Apartment,
}

struct Apartment;

impl Apartment {
    fn init() -> anyhow::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Host(HWND);

impl Host {
    fn create() -> anyhow::Result<Self> {
        // The window must be visible to the compositor for CapturePreview.
        // Its entire rectangle lies outside the Windows virtual desktop.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC").as_ptr(),
                std::ptr::null(),
                WS_POPUP | WS_VISIBLE | WS_DISABLED,
                GetSystemMetrics(SM_XVIRTUALSCREEN) - MAX_IMAGE_EDGE as i32 - 32,
                GetSystemMetrics(SM_YVIRTUALSCREEN) - MAX_IMAGE_EDGE as i32 - 32,
                MAX_IMAGE_EDGE as i32,
                MAX_IMAGE_EDGE as i32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        ensure!(
            !hwnd.is_null(),
            "Unable to create the offscreen render host"
        );
        Ok(Self(HWND(hwnd)))
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.0.0) };
    }
}

struct Controller(ICoreWebView2Controller);

impl Drop for Controller {
    fn drop(&mut self) {
        let _ = unsafe { self.0.Close() };
    }
}

enum Event {
    Message(Box<Reply>),
    ProcessFailed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reply {
    #[serde(default)]
    ready: bool,
    #[serde(default)]
    id: String,
    error: Option<String>,
    #[serde(flatten)]
    metrics: Option<Metrics>,
    svg: Option<String>,
    #[serde(default)]
    x: f32,
    #[serde(default)]
    y: f32,
    #[serde(default)]
    viewport_width: f32,
    #[serde(default)]
    viewport_height: f32,
    #[serde(default)]
    foreign_objects: u32,
    #[serde(default)]
    overflowing_labels: u32,
}

fn wait<T>(receiver: &Receiver<T>, deadline: Instant) -> Result<T, Failure> {
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(Failure::Timeout);
        };
        match receiver.try_recv() {
            Ok(result) => return Ok(result),
            Err(TryRecvError::Disconnected) => {
                return Err(Failure::Unavailable("Renderer disconnected".into()));
            }
            Err(TryRecvError::Empty) => {}
        }
        let mut message = MSG::default();
        unsafe {
            if PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            } else {
                MsgWaitForMultipleObjectsEx(
                    0,
                    std::ptr::null(),
                    remaining.as_millis().clamp(1, u32::MAX as u128) as u32,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                );
            }
        }
    }
}

fn wait_for_startup<T>(receiver: &Receiver<T>, deadline: Instant) -> Result<T, Failure> {
    let result = wait(receiver, deadline);
    if matches!(result, Err(Failure::Timeout)) {
        // Give a completion already on the way a chance to release its COM
        // object on this apartment before the offscreen host is destroyed.
        let _ = wait(receiver, Instant::now() + Duration::from_millis(400));
    }
    result
}

fn unavailable(error: impl std::fmt::Display) -> Failure {
    Failure::Unavailable(error.to_string())
}

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

fn read_string(
    read: impl FnOnce(*mut PWSTR) -> webview2_windows::core::Result<()>,
) -> webview2_windows::core::Result<String> {
    let mut pointer = PWSTR::null();
    let result = read(&mut pointer);
    let text = CoTaskMemPWSTR::from(pointer);
    result?;
    Ok(text.to_string())
}

fn environment(root: &Path, deadline: Instant) -> Result<ICoreWebView2Environment, Failure> {
    let profile = root.join("chat-renderer-webview2");
    for name in [
        "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
        "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER",
        "WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER",
        "WEBVIEW2_WAIT_FOR_SCRIPT_DEBUGGER",
    ] {
        if std::env::var_os(name).is_some() {
            return Err(unavailable(format!("Isolated renderer disallows {name}")));
        }
    }
    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER")
        .is_some_and(|value| Path::new(&value) != profile)
    {
        return Err(unavailable(
            "WebView2 user data override conflicts with the isolated render profile",
        ));
    }
    std::fs::create_dir_all(&profile).map_err(unavailable)?;
    let requested_folder = wide(&profile);
    let scheme = CoreWebView2CustomSchemeRegistration::new(SCHEME.into());
    let options = CoreWebView2EnvironmentOptions::default();
    let (send, receive) = mpsc::channel();
    unsafe {
        scheme.set_has_authority_component(true);
        scheme.set_treat_as_secure(true);
        scheme.set_allowed_origins(vec![ALLOWED_ORIGIN.into()]);
        options.set_scheme_registrations(vec![Some(scheme.into())]);
        options.set_exclusive_user_data_folder_access(true);
        options.set_additional_browser_arguments(
            "--disable-background-networking --disable-component-update --disable-domain-reliability \
             --no-pings --disable-features=CalculateNativeWinOcclusion,msSmartScreenProtection"
                .into(),
        );
        let options: ICoreWebView2EnvironmentOptions = options.into();
        let callback =
            CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |ok, env| {
                let result = ok
                    .map_err(unavailable)
                    .and_then(|()| env.ok_or_else(|| unavailable("No renderer environment")));
                let _ = send.send(result);
                Ok(())
            }));
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            PCWSTR(requested_folder.as_ptr()),
            &options,
            &callback,
        )
        .map_err(unavailable)?;
    }
    let result = wait_for_startup(&receive, deadline)??;
    let reported = result
        .cast::<ICoreWebView2Environment7>()
        .map_err(unavailable)?;
    let actual =
        read_string(|folder| unsafe { reported.UserDataFolder(folder) }).map_err(unavailable)?;
    let actual = std::fs::canonicalize(actual).map_err(unavailable)?;
    if actual != std::fs::canonicalize(profile).map_err(unavailable)? {
        return Err(unavailable(
            "WebView2 reported a different user data folder",
        ));
    }
    Ok(result)
}

fn controller(
    environment: &ICoreWebView2Environment,
    host: &Host,
    deadline: Instant,
) -> Result<Controller, Failure> {
    let (send, receive) = mpsc::channel();
    let callback =
        CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |ok, value| {
            let result = ok.map_err(unavailable).and_then(|()| {
                value
                    .map(Controller)
                    .ok_or_else(|| unavailable("No renderer controller"))
            });
            let _ = send.send(result);
            Ok(())
        }));
    unsafe { environment.CreateCoreWebView2Controller(host.0, &callback) }.map_err(unavailable)?;
    wait_for_startup(&receive, deadline)?
}

fn setup(
    page: &ICoreWebView2,
    environment: ICoreWebView2Environment,
) -> anyhow::Result<Receiver<Event>> {
    let (send, receive) = mpsc::channel();
    let mut token = 0;
    unsafe {
        let settings = page.Settings()?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetAreDevToolsEnabled(false)?;
        settings.SetAreDefaultContextMenusEnabled(false)?;
        settings.SetAreDefaultScriptDialogsEnabled(false)?;
        settings.SetIsBuiltInErrorPageEnabled(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        settings.SetIsZoomControlEnabled(false)?;
        settings.SetIsWebMessageEnabled(true)?;
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings3>() {
            settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
        }

        // An all-source filter is required, including requests by frames and workers.
        page.cast::<ICoreWebView2_22>()?
            .AddWebResourceRequestedFilterWithRequestSourceKinds(
                w!("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        page.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let deny = environment.CreateWebResourceResponse(
                        None::<&IStream>, 403, w!("Forbidden"), w!("Cache-Control: no-store\r\n"),
                    )?;
                    args.SetResponse(&deny)?;
                    let request = args.Request()?;
                    let uri = read_string(|uri| request.Uri(uri))?;
                    let method = read_string(|method| request.Method(method))?;
                    let asset = if method == "GET" {
                        uri.strip_prefix(ORIGIN).and_then(|name| {
                            ASSETS.iter().find(|(relative, _, _)| *relative == name)
                        })
                    } else {
                        None
                    };
                    if let Some((name, mime, bytes)) = asset {
                        let stream = SHCreateMemStream(Some(bytes))
                            .ok_or_else(|| webview2_windows::core::Error::from_hresult(E_OUTOFMEMORY))?;
                        let headers = wide(format!(
                            "Content-Type: {mime}\r\nContent-Security-Policy: {CSP}\r\nAccess-Control-Allow-Origin: {ALLOWED_ORIGIN}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\n"
                        ));
                        qa_log("resource", &format!("allow {name}"));
                        let response = environment.CreateWebResourceResponse(&stream, 200, w!("OK"), PCWSTR(headers.as_ptr()))?;
                        args.SetResponse(&response)?;
                    } else {
                        qa_log("resource", "deny");
                    }
                }
                Ok(())
            })), &mut token,
        )?;

        let navigated = Rc::new(Cell::new(false));
        page.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let uri = read_string(|uri| args.Uri(uri))?;
                    if uri == ENTRY && !navigated.replace(true) {
                        return Ok(());
                    }
                    args.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        page.add_FrameNavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        page.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;

        let failed = send.clone();
        page.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, _| {
                let _ = failed.send(Event::ProcessFailed);
                Ok(())
            })),
            &mut token,
        )?;
        page.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let origin = read_string(|source| args.Source(source))?;
                    if origin != ENTRY {
                        return Ok(());
                    }
                    let text = read_string(|value| args.WebMessageAsJson(value))?;
                    if text.len() <= MAX_SVG * 2
                        && let Ok(parsed) = serde_json::from_str(&text)
                    {
                        let _ = send.send(Event::Message(Box::new(parsed)));
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(receive)
}

impl Renderer for WebViewRenderer {
    fn start(root: &Path, deadline: Instant) -> Result<Self, Failure> {
        let apartment = Apartment::init().map_err(unavailable)?;
        let host = Host::create().map_err(unavailable)?;
        let environment = environment(root, deadline)?;
        let controller = controller(&environment, &host, deadline)?;
        let page = unsafe { controller.0.CoreWebView2() }.map_err(unavailable)?;
        let messages = setup(&page, environment).map_err(unavailable)?;
        unsafe {
            controller.0.SetIsVisible(true).map_err(unavailable)?;
            controller
                .0
                .SetBounds(RECT {
                    left: 0,
                    top: 0,
                    right: 4096,
                    bottom: 1024,
                })
                .map_err(unavailable)?;
            page.Navigate(w!("threadterm-renderer://local/index.html"))
                .map_err(unavailable)?;
        }
        loop {
            match wait(&messages, deadline)? {
                Event::Message(reply) if reply.ready => break,
                Event::Message(_) => {}
                Event::ProcessFailed => return Err(unavailable("Renderer failed during startup")),
            }
        }
        Ok(Self {
            controller,
            page,
            messages,
            next_id: 0,
            fonts: None,
            _host: host,
            _apartment: apartment,
        })
    }

    fn render(&mut self, request: &Request, deadline: Instant) -> Outcome {
        self.set_capture_scale(request.scale).map_err(unavailable)?;
        if request.kind == Kind::Mermaid {
            // A formula may have reduced the surface to only a few pixels.
            // Give viewport-dependent diagram layouts their regular canvas.
            let scale = request.scale;
            self.set_bounds((1440. * scale).ceil() as i32, (900. * scale).ceil() as i32)
                .map_err(unavailable)?;
        }
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id.to_string();
        let mut message = serde_json::to_value(request).map_err(unavailable)?;
        message["id"] = serde_json::Value::String(id.clone());
        let reply = self.exchange(message, &id, deadline)?;
        let metrics = reply
            .metrics
            .filter(|metrics| metrics.valid())
            .ok_or_else(|| unavailable("Invalid image geometry"))?;
        let (png, svg) = if request.kind == Kind::Mermaid {
            let svg = reply
                .svg
                .filter(|svg| svg.len() <= MAX_SVG)
                .ok_or(Failure::TooLarge)?;
            qa_log(
                "diagram",
                &format!(
                    "foreignObject={} labelOverflow={}",
                    reply.foreign_objects, reply.overflowing_labels
                ),
            );
            self.raster_svg(svg, request.scale, deadline)?
        } else {
            self.fit_capture(&reply, metrics, request.scale)?;
            let reply = self.exchange(
                serde_json::json!({"id":id,"phase":"capture"}),
                &id,
                deadline,
            )?;
            let capture = self.capture(deadline)?;
            let png = crop(&capture, &reply, metrics)
                .map_err(|error| Failure::Unavailable(error.to_string()))?;
            (png, None)
        };
        if Instant::now() >= deadline {
            return Err(Failure::Timeout);
        }
        decode(metrics, png, svg).ok_or_else(|| unavailable("Invalid raster"))
    }
}

impl WebViewRenderer {
    fn exchange(
        &self,
        message: serde_json::Value,
        id: &str,
        deadline: Instant,
    ) -> Result<Box<Reply>, Failure> {
        let message = wide(message.to_string());
        unsafe { self.page.PostWebMessageAsJson(PCWSTR(message.as_ptr())) }.map_err(unavailable)?;
        loop {
            match wait(&self.messages, deadline)? {
                Event::Message(mut reply) if reply.id == id => {
                    if let Some(error) = reply.error.take() {
                        return Err(Failure::Invalid(error.chars().take(4096).collect()));
                    }
                    return Ok(reply);
                }
                Event::Message(_) => {}
                Event::ProcessFailed => return Err(unavailable("Renderer process exited")),
            }
        }
    }

    fn fit_capture(&self, reply: &Reply, metrics: Metrics, scale: f32) -> Result<(), Failure> {
        let width = ((reply.x + metrics.width) * scale).ceil() + 2.;
        let height = ((reply.y + metrics.height) * scale).ceil() + 2.;
        if width > MAX_IMAGE_EDGE as f32
            || height > MAX_IMAGE_EDGE as f32
            || width * height > MAX_IMAGE_PIXELS as f32
        {
            return Err(Failure::Invalid(
                "Formula exceeds the capture size limit".into(),
            ));
        }
        self.set_bounds((width as i32).max(64), (height as i32).max(32))
            .map_err(unavailable)
    }

    fn set_bounds(&self, width: i32, height: i32) -> webview2_windows::core::Result<()> {
        unsafe {
            self.controller.0.SetBounds(RECT {
                left: 0,
                top: 0,
                right: width.min(MAX_IMAGE_EDGE as i32),
                bottom: height.min(MAX_IMAGE_EDGE as i32),
            })
        }
    }

    fn set_capture_scale(&self, scale: f32) -> anyhow::Result<()> {
        let controller = self.controller.0.cast::<ICoreWebView2Controller3>()?;
        unsafe {
            controller.SetShouldDetectMonitorScaleChanges(false)?;
            controller.SetBoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS)?;
            controller.SetRasterizationScale(f64::from(scale))?;
        }
        Ok(())
    }

    fn capture(&self, deadline: Instant) -> Result<Vec<u8>, Failure> {
        let stream =
            unsafe { CreateStreamOnHGlobal(HGLOBAL::default(), true) }.map_err(unavailable)?;
        let (send, receive) = mpsc::channel();
        let keep_alive = stream.clone();
        let callback = CapturePreviewCompletedHandler::create(Box::new(move |result| {
            let _keep_alive = keep_alive;
            let _ = send.send(result.map_err(unavailable));
            Ok(())
        }));
        unsafe {
            self.page.CapturePreview(
                COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                &stream,
                &callback,
            )
        }
        .map_err(unavailable)?;
        wait(&receive, deadline)??;
        read_capture(&stream).map_err(unavailable)
    }

    fn raster_svg(
        &mut self,
        svg: String,
        scale: f32,
        deadline: Instant,
    ) -> Result<(Vec<u8>, Option<String>), Failure> {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(Failure::Timeout);
        };
        let slot = RasterSlot::acquire()?;
        let (send, receive) = mpsc::channel();
        let fonts = self.fonts.clone();
        std::thread::Builder::new()
            .name("chat-diagram-raster".into())
            .spawn(move || {
                let fonts = fonts.unwrap_or_else(|| {
                    let mut fonts = usvg::fontdb::Database::new();
                    fonts.load_system_fonts();
                    fonts.set_sans_serif_family(crate::UI_FONT);
                    Arc::new(fonts)
                });
                let png = rasterize(&svg, scale, fonts.clone());
                drop(slot);
                let _ = send.send((fonts, svg, png));
            })
            .map_err(unavailable)?;
        let (fonts, svg, png) = receive
            .recv_timeout(remaining)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => Failure::Timeout,
                mpsc::RecvTimeoutError::Disconnected => unavailable("Diagram raster worker exited"),
            })?;
        self.fonts = Some(fonts);
        Ok((
            png.map_err(|error| Failure::Invalid(error.to_string()))?,
            Some(svg),
        ))
    }
}

// If native rasterization exceeds the deadline, the browser can close on
// time. At most one bounded SVG raster can still be unwinding in the process.
static RASTER_OCCUPIED: AtomicBool = AtomicBool::new(false);

struct RasterSlot;

impl RasterSlot {
    fn acquire() -> Result<Self, Failure> {
        if RASTER_OCCUPIED.swap(true, Ordering::AcqRel) {
            Err(unavailable("A diagram raster is still finishing"))
        } else {
            Ok(Self)
        }
    }
}

impl Drop for RasterSlot {
    fn drop(&mut self) {
        RASTER_OCCUPIED.store(false, Ordering::Release);
    }
}

fn rasterize(
    svg: &str,
    scale: f32,
    fontdb: Arc<usvg::fontdb::Database>,
) -> anyhow::Result<Vec<u8>> {
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            resolve_data: Box::new(|_, _, _| None),
        },
        fontdb,
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(svg, &options)?;
    let (width, height) = (tree.size().width(), tree.size().height());
    let scale = scale
        .min(MAX_IMAGE_EDGE as f32 / width)
        .min(MAX_IMAGE_EDGE as f32 / height)
        .min((MAX_IMAGE_PIXELS as f32 / (width * height)).sqrt() * 0.99);
    let width = (width * scale).ceil() as u32;
    let height = (height * scale).ceil() as u32;
    let mut raster = tiny_skia::Pixmap::new(width, height).context("Diagram is too large")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut raster.as_mut(),
    );
    let mut rgba = raster.take();
    for pixel in rgba.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha > 0 && alpha < 255 {
            for byte in &mut pixel[..3] {
                *byte = ((u32::from(*byte) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    encode_png(&rgba, width, height)
}

fn read_capture(stream: &IStream) -> anyhow::Result<Vec<u8>> {
    let global = unsafe { GetHGlobalFromStream(stream)? };
    let length = unsafe { GlobalSize(global) };
    ensure!(
        length > 0 && length <= MAX_PNG,
        "Empty or oversized render capture"
    );
    let data = unsafe { GlobalLock(global) }.cast::<u8>();
    ensure!(!data.is_null(), "Failed to lock the render capture");
    let bytes = unsafe { std::slice::from_raw_parts(data, length).to_vec() };
    let _ = unsafe { GlobalUnlock(global) };
    Ok(bytes)
}

fn crop(capture: &[u8], reply: &Reply, metrics: Metrics) -> anyhow::Result<Vec<u8>> {
    ensure!(
        reply.viewport_width > 0. && reply.viewport_height > 0. && reply.x >= 0. && reply.y >= 0.,
        "Invalid capture viewport",
    );
    let mut reader = image::ImageReader::with_format(Cursor::new(capture), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_EDGE);
    limits.max_image_height = Some(MAX_IMAGE_EDGE);
    limits.max_alloc = Some(u64::from(MAX_IMAGE_PIXELS) * 4);
    reader.limits(limits);
    let image = reader.decode()?.into_rgba8();
    let (width, height) = image.dimensions();
    let sx = width as f32 / reply.viewport_width;
    let sy = height as f32 / reply.viewport_height;
    let left = (reply.x * sx).floor() as u32;
    let top = (reply.y * sy).floor() as u32;
    let right = ((reply.x + metrics.width) * sx).ceil() as u32;
    let bottom = ((reply.y + metrics.height) * sy).ceil() as u32;
    if right > width || bottom > height || right <= left || bottom <= top {
        return Err(anyhow!("Formula exceeds the capture viewport"));
    }
    let crop = image::imageops::crop_imm(&image, left, top, right - left, bottom - top).to_image();
    encode_png(crop.as_raw(), crop.width(), crop.height())
}

fn encode_png(rgba: &[u8], width: u32, height: u32) -> anyhow::Result<Vec<u8>> {
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png).write_image(
        rgba,
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(png)
}
