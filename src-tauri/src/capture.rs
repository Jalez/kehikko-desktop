//! A picture of part of this window's own web view, for the host's feedback
//! dialog.
//!
//! ## Why the shell, and why this way
//!
//! A person sending feedback about a module may tick "Screenshot of the
//! module". The host's page cannot take that picture: the module is a frame
//! from another origin, and nothing in a browser lets a page read another
//! site's pixels. This program owns the window, so the host's page asks it
//! (`src/host/shellCapture.ts` in Jalez/kehikko holds the page's half).
//!
//! The picture is taken with `WKWebView.takeSnapshot(with:)`, its `rect` set to
//! the region asked for. That draws what WebKit composited for THIS web view,
//! frames from other origins included, and nothing else: not other windows, not
//! the desktop, not another app. Because it reads the app's own view and not the
//! screen, it needs no Screen Recording permission and no new entitlement.
//! `CGWindowListCreateImage` (deprecated) and ScreenCaptureKit (needs that
//! permission) were the alternatives and are worse for exactly that reason.
//!
//! ## The contract
//!
//! - `capture_available` → `{ "version": 1 }`. Nothing else: it is how the page
//!   learns this shell has the other command. A shell without it rejects, and
//!   the dialog says the screenshot is not available in this version.
//! - `capture_region({ x, y, width, height })` → `{ "png": <base64> }`. The rect
//!   is in CSS pixels of the main window's web view, from
//!   `getBoundingClientRect`. It is multiplied by the view's page zoom to get
//!   the view's points; WebKit renders at the window's backing scale, so the PNG
//!   is in device pixels (twice the CSS size on a Retina screen).
//!
//! ## What keeps it narrow
//!
//! - **Who may call.** `permissions/capture.toml` makes the two commands
//!   nameable and `capabilities/capture.json` grants them to window `main` at the
//!   host's loopback origins only (and `grant_commands_to` in `lib.rs` adds the
//!   one configured port at runtime, as for the updater and the lid). Tauri judges a remote call by the origin
//!   of the frame that sent it, so a module's frame — another port — is refused,
//!   and a module has no `__TAURI_INTERNALS__` or invoke key to call with in the
//!   first place. On top of that, `capture_region` itself refuses unless the call
//!   came to window `main`, that window is showing the host's page, and (when
//!   the request says its origin) the caller is the host's page: `caller_allowed`.
//! - **What may be taken.** Only a rect inside the web view: one that starts
//!   outside it, runs past its edge, or is larger than it is refused with a
//!   sentence (`region`). One picture at a time.
//! - **Where it goes.** Back to the page that asked, as the command's answer,
//!   and nowhere else: no file is written, nothing is sent, and the picture is
//!   never logged. Nothing is captured unless the page calls.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use crate::GRANTED_PORTS;

/// What `capture_available` says. The page wants at least this.
pub const VERSION: u32 = 1;

/// How far past the view's edge a rect may reach and still be taken, in CSS
/// pixels. The page rounds `getBoundingClientRect` to whole pixels, so a
/// container flush with the right edge can come out half a pixel wider than the
/// view. That much is trimmed; anything more is refused.
const ROUNDING: f64 = 1.0;

/// How long to wait for WebKit to hand the picture back.
const PATIENCE: Duration = Duration::from_secs(10);

/// The port this window shows the host's page on, when it is not one of
/// `GRANTED_PORTS`. Set once, in `serve_on`.
static PAGE_PORT: OnceLock<u16> = OnceLock::new();

/// Whether a picture is being taken now.
static TAKING: AtomicBool = AtomicBool::new(false);

/// A region as asked for, in CSS pixels of the web view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Asked {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// A region to take, in the web view's points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The region to take, or the sentence saying why not.
///
/// `view` is the web view's size in points and `zoom` its page zoom, so the
/// view is `view / zoom` CSS pixels. The rect must start inside the view, be at
/// least a pixel each way, and end inside it (within `ROUNDING`, which is
/// trimmed). That also bounds it: nothing larger than the window is taken.
pub fn region(asked: Asked, view: (f64, f64), zoom: f64) -> Result<Region, String> {
    let Asked {
        x,
        y,
        width,
        height,
    } = asked;
    if ![x, y, width, height].iter().all(|n| n.is_finite()) {
        return Err("The region to capture was not four numbers.".into());
    }
    let sized = |n: f64| n.is_finite() && n >= 1.0;
    if !(zoom.is_finite() && zoom > 0.0 && sized(view.0) && sized(view.1)) {
        return Err("The window has no size to capture from right now.".into());
    }
    if width < 1.0 || height < 1.0 {
        return Err("The region to capture is empty.".into());
    }
    let (wide, tall) = (view.0 / zoom, view.1 / zoom);
    if x < 0.0 || y < 0.0 || x >= wide || y >= tall {
        return Err("The region to capture starts outside the window.".into());
    }
    if x + width > wide + ROUNDING || y + height > tall + ROUNDING {
        return Err(concat!(
            "The region to capture runs past the edge of the window. ",
            "Bring the whole container into view and try again."
        )
        .into());
    }
    let width = width.min(wide - x);
    let height = height.min(tall - y);
    Ok(Region {
        x: x * zoom,
        y: y * zoom,
        width: width * zoom,
        height: height * zoom,
    })
}

/// Whether `url` is the host's page: plain http on loopback, on a port the host
/// is served on.
pub fn host_origin(url: &tauri::Url, page_port: Option<u16>) -> bool {
    url.scheme() == "http"
        && matches!(url.host_str(), Some("127.0.0.1") | Some("localhost"))
        && url
            .port()
            .is_some_and(|port| GRANTED_PORTS.contains(&port) || Some(port) == page_port)
}

/// Whether a call may take a picture: it came to window `main`, that window
/// shows the host's page (`shown`), and the request's own origin, when it says
/// one, is the host's page too. A request that says an origin which is not a
/// URL is refused.
pub fn caller_allowed(
    label: &str,
    shown: Option<&tauri::Url>,
    origin: Option<&str>,
    page_port: Option<u16>,
) -> bool {
    if label != "main" {
        return false;
    }
    let Some(shown) = shown else { return false };
    if !host_origin(shown, page_port) {
        return false;
    }
    match origin {
        None => true,
        Some(origin) => origin
            .parse::<tauri::Url>()
            .is_ok_and(|url| host_origin(&url, page_port)),
    }
}

/// Remember the port the host is actually on, when that is not one of
/// `GRANTED_PORTS`, for `caller_allowed`. Tauri's grant for that port is
/// `grant_commands_to` in `lib.rs`, as for the updater and the lid: the bundled
/// host's port is configurable, and a dialog on 4171 whose capture is refused
/// would say "not available" for no reason.
pub fn serve_on(port: u16) {
    if !GRANTED_PORTS.contains(&port) {
        let _ = PAGE_PORT.set(port);
    }
}

/// Whether this shell can take a picture. Only on macOS, where the web view is
/// WebKit's; elsewhere it rejects, and the page says "not available".
#[tauri::command]
pub fn capture_available() -> Result<serde_json::Value, String> {
    if cfg!(target_os = "macos") {
        Ok(serde_json::json!({ "version": VERSION }))
    } else {
        Err("This app cannot take a picture of its window on this system.".into())
    }
}

/// A picture of one region of the main web view, as base64 PNG.
#[tauri::command]
pub async fn capture_region(
    webview: tauri::Webview,
    request: tauri::ipc::Request<'_>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<serde_json::Value, String> {
    let origin = request
        .headers()
        .get("Origin")
        .map(|v| v.to_str().unwrap_or("\u{0}"));
    let shown = webview.url().ok();
    if !caller_allowed(
        webview.label(),
        shown.as_ref(),
        origin,
        PAGE_PORT.get().copied(),
    ) {
        return Err("Only Kehikot's own page can ask for a picture of the window.".into());
    }
    if TAKING.swap(true, Ordering::SeqCst) {
        return Err("A picture is already being taken.".into());
    }
    let asked = Asked {
        x,
        y,
        width,
        height,
    };
    let said = tauri::async_runtime::spawn_blocking(move || take(&webview, asked))
        .await
        .unwrap_or_else(|_| Err("The app could not take the picture.".into()));
    TAKING.store(false, Ordering::SeqCst);
    let png = said?;
    Ok(serde_json::json!({ "png": encode(&png) }))
}

fn encode(png: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(png)
}

/// Ask WebKit for the picture on the main thread and wait for it here.
#[cfg(target_os = "macos")]
fn take(webview: &tauri::Webview, asked: Asked) -> Result<Vec<u8>, String> {
    let (tx, rx) = std::sync::mpsc::channel::<Result<Vec<u8>, String>>();
    let sent = webview.with_webview(move |platform| {
        // On the main thread: `with_webview` runs this on it.
        let view = platform.inner() as *const objc2_web_kit::WKWebView;
        if view.is_null() {
            let _ = tx.send(Err("The app could not reach its web view.".into()));
            return;
        }
        unsafe { snapshot(&*view, asked, tx) };
    });
    if let Err(e) = sent {
        return Err(format!("The app could not reach its web view ({e})."));
    }
    rx.recv_timeout(PATIENCE)
        .unwrap_or_else(|_| Err("The app did not get the picture back in time.".into()))
}

#[cfg(not(target_os = "macos"))]
fn take(_webview: &tauri::Webview, _asked: Asked) -> Result<Vec<u8>, String> {
    Err("This app cannot take a picture of its window on this system.".into())
}

/// Measure the view, check the region against it, and start the snapshot. The
/// answer goes down `tx` exactly once.
///
/// # Safety
/// Main thread only, with `view` a live `WKWebView`.
#[cfg(target_os = "macos")]
unsafe fn snapshot(
    view: &objc2_web_kit::WKWebView,
    asked: Asked,
    tx: std::sync::mpsc::Sender<Result<Vec<u8>, String>>,
) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSImage;
    use objc2_foundation::{NSError, NSPoint, NSRect, NSSize};
    use objc2_web_kit::WKSnapshotConfiguration;

    let Some(mtm) = MainThreadMarker::new() else {
        let _ = tx.send(Err("The app could not take the picture.".into()));
        return;
    };
    let bounds = view.bounds();
    let zoom = unsafe { view.pageZoom() };
    let region = match region(asked, (bounds.size.width, bounds.size.height), zoom) {
        Ok(region) => region,
        Err(why) => {
            let _ = tx.send(Err(why));
            return;
        }
    };

    let config = unsafe { WKSnapshotConfiguration::new(mtm) };
    // WKWebView's coordinates are flipped (origin top left), as the page's are.
    unsafe {
        config.setRect(NSRect::new(
            NSPoint::new(region.x, region.y),
            NSSize::new(region.width, region.height),
        ));
    }
    let done = block2::RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
        let said = unsafe { png_of(image.as_ref(), error.as_ref()) };
        let _ = tx.send(said);
    });
    unsafe { view.takeSnapshotWithConfiguration_completionHandler(Some(&config), &done) };
}

/// The snapshot as PNG bytes, or WebKit's reason.
#[cfg(target_os = "macos")]
unsafe fn png_of(
    image: Option<&objc2_app_kit::NSImage>,
    error: Option<&objc2_foundation::NSError>,
) -> Result<Vec<u8>, String> {
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_foundation::NSDictionary;

    let Some(image) = image else {
        let why = error
            .map(|e| e.localizedDescription().to_string())
            .unwrap_or_default();
        return Err(if why.is_empty() {
            "WebKit took no picture.".into()
        } else {
            format!("WebKit took no picture: {why}")
        });
    };
    // TIFF first because it carries the image at its pixel size, which a
    // bitmap rep can then write out as PNG.
    let tiff = image
        .TIFFRepresentation()
        .ok_or("The picture could not be read.")?;
    let bitmap =
        NSBitmapImageRep::imageRepWithData(&tiff).ok_or("The picture could not be read.")?;
    let png = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .ok_or("The picture could not be made into a PNG.")?;
    Ok(png.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(x: f64, y: f64, width: f64, height: f64) -> Asked {
        Asked {
            x,
            y,
            width,
            height,
        }
    }

    fn url(s: &str) -> tauri::Url {
        s.parse().expect("a URL")
    }

    const VIEW: (f64, f64) = (1440.0, 900.0);

    #[test]
    fn a_region_inside_the_view_is_taken_as_asked() {
        assert_eq!(
            region(asked(10.0, 20.0, 300.0, 200.0), VIEW, 1.0),
            Ok(Region {
                x: 10.0,
                y: 20.0,
                width: 300.0,
                height: 200.0
            })
        );
        assert_eq!(
            region(asked(0.0, 0.0, 1440.0, 900.0), VIEW, 1.0)
                .unwrap()
                .width,
            1440.0
        );
    }

    #[test]
    fn page_zoom_turns_css_pixels_into_points() {
        // At 125% the 1440-point view is 1152 CSS pixels wide.
        assert_eq!(
            region(asked(100.0, 40.0, 400.0, 200.0), VIEW, 1.25),
            Ok(Region {
                x: 125.0,
                y: 50.0,
                width: 500.0,
                height: 250.0
            })
        );
        assert!(region(asked(0.0, 0.0, 1440.0, 900.0), VIEW, 1.25).is_err());
    }

    #[test]
    fn rounding_past_the_edge_is_trimmed() {
        let r = region(asked(1140.0, 600.0, 301.0, 301.0), VIEW, 1.0).unwrap();
        assert_eq!((r.width, r.height), (300.0, 300.0));
    }

    #[test]
    fn a_region_past_the_edge_or_larger_than_the_view_is_refused() {
        for a in [
            asked(1140.0, 0.0, 302.0, 10.0),
            asked(0.0, 600.0, 10.0, 302.0),
            asked(0.0, 0.0, 1442.0, 900.0),
            asked(0.0, 0.0, 1440.0, 1e9),
        ] {
            let why = region(a, VIEW, 1.0).unwrap_err();
            assert!(why.contains("past the edge"), "{a:?}: {why}");
        }
    }

    #[test]
    fn a_region_that_starts_outside_the_view_is_refused() {
        for a in [
            asked(-1.0, 0.0, 10.0, 10.0),
            asked(0.0, -0.5, 10.0, 10.0),
            asked(1440.0, 0.0, 1.0, 1.0),
            asked(0.0, 900.0, 1.0, 1.0),
        ] {
            assert!(
                region(a, VIEW, 1.0).unwrap_err().contains("outside"),
                "{a:?}"
            );
        }
    }

    #[test]
    fn an_empty_or_nonsense_region_is_refused() {
        assert!(region(asked(0.0, 0.0, 0.0, 10.0), VIEW, 1.0)
            .unwrap_err()
            .contains("empty"));
        assert!(region(asked(0.0, 0.0, 10.0, 0.5), VIEW, 1.0)
            .unwrap_err()
            .contains("empty"));
        assert!(region(asked(0.0, 0.0, -10.0, 10.0), VIEW, 1.0).is_err());
        for n in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(region(asked(n, 0.0, 10.0, 10.0), VIEW, 1.0).is_err());
            assert!(region(asked(0.0, 0.0, n, 10.0), VIEW, 1.0).is_err());
        }
    }

    #[test]
    fn a_view_with_no_size_or_zoom_takes_nothing() {
        assert!(region(asked(0.0, 0.0, 10.0, 10.0), (0.0, 0.0), 1.0).is_err());
        assert!(region(asked(0.0, 0.0, 10.0, 10.0), VIEW, 0.0).is_err());
        assert!(region(asked(0.0, 0.0, 10.0, 10.0), VIEW, f64::NAN).is_err());
    }

    #[test]
    fn the_hosts_page_is_a_host_origin() {
        for s in [
            "http://127.0.0.1:4170/",
            "http://localhost:4170",
        ] {
            assert!(host_origin(&url(s), None), "{s}");
        }
        assert!(host_origin(&url("http://127.0.0.1:4171/"), Some(4171)));
        // A checkout's page is the host's only when this window is on it.
        assert!(host_origin(&url("http://127.0.0.1:4181/x?y"), Some(4181)));
        assert!(!host_origin(&url("http://localhost:4181"), None));
    }

    #[test]
    fn a_module_or_anything_else_is_not() {
        for s in [
            "http://127.0.0.1:20300/", // a module's port
            "http://127.0.0.1:4171/",  // a port this window is not showing the host on
            "https://127.0.0.1:4170/",
            "http://example.com:4170/",
            "http://127.0.0.2:4170/",
            "http://127.0.0.1/",
            "tauri://localhost/index.html", // the waiting room
            "file:///Users/x/index.html",
        ] {
            assert!(!host_origin(&url(s), Some(4172)), "{s}");
        }
    }

    #[test]
    fn only_the_hosts_page_in_the_main_window_may_ask() {
        let host = url("http://127.0.0.1:4170/");
        assert!(caller_allowed("main", Some(&host), None, None));
        assert!(caller_allowed(
            "main",
            Some(&host),
            Some("http://127.0.0.1:4170"),
            None
        ));

        // Another window, or none showing anything known.
        assert!(!caller_allowed("other", Some(&host), None, None));
        assert!(!caller_allowed("main", None, None, None));
        // The window has gone somewhere else than the host's page.
        assert!(!caller_allowed(
            "main",
            Some(&url("http://127.0.0.1:20300/")),
            None,
            None
        ));
        assert!(!caller_allowed(
            "main",
            Some(&url("tauri://localhost/index.html")),
            None,
            None
        ));
        // The request came from a module's frame on the host's page.
        assert!(!caller_allowed(
            "main",
            Some(&host),
            Some("http://127.0.0.1:20300"),
            None
        ));
        assert!(!caller_allowed("main", Some(&host), Some("null"), None));
        assert!(!caller_allowed("main", Some(&host), Some(""), None));
        // An Origin header that is not text (`capture_region` reads it as NUL).
        assert!(!caller_allowed("main", Some(&host), Some("\u{0}"), None));
    }

    #[test]
    fn a_host_on_a_configured_port_may_ask_and_only_on_that_port() {
        let host = url("http://localhost:4171/");
        assert!(caller_allowed(
            "main",
            Some(&host),
            Some("http://localhost:4171"),
            Some(4171)
        ));
        assert!(caller_allowed("main", Some(&host), None, Some(4171)));
        // Not remembered: 4171 is nobody's.
        assert!(!caller_allowed("main", Some(&host), None, None));
        // Remembered, but the page or the request is on another port.
        assert!(!caller_allowed(
            "main",
            Some(&url("http://localhost:4172/")),
            None,
            Some(4171)
        ));
        assert!(!caller_allowed(
            "main",
            Some(&host),
            Some("http://localhost:4172"),
            Some(4171)
        ));
        // The fixed ports stay the host's alongside it.
        assert!(caller_allowed(
            "main",
            Some(&url("http://127.0.0.1:4170/")),
            None,
            Some(4171)
        ));
    }

    #[test]
    fn rounding_is_trimmed_in_css_pixels_before_zoom() {
        // At 200% the 1440x900-point view is 720x450 CSS pixels.
        let r = region(asked(620.0, 350.0, 101.0, 100.5), VIEW, 2.0).unwrap();
        assert_eq!(
            r,
            Region {
                x: 1240.0,
                y: 700.0,
                width: 200.0,
                height: 200.0
            }
        );
        assert!(region(asked(620.0, 350.0, 102.0, 10.0), VIEW, 2.0).is_err());
    }

    #[test]
    fn capture_says_version_one() {
        if cfg!(target_os = "macos") {
            assert_eq!(
                capture_available().unwrap(),
                serde_json::json!({ "version": 1 })
            );
        } else {
            assert!(capture_available().is_err());
        }
    }

    #[test]
    fn the_png_goes_back_as_standard_base64() {
        assert_eq!(encode(b""), "");
        assert_eq!(encode(&[0x89, b'P', b'N', b'G']), "iVBORw==");
        assert_eq!(encode(b"foobar"), "Zm9vYmFy");
    }

    /// The permission file names exactly the two commands, and the capability
    /// grants it to window `main` at the host's own loopback origins and no
    /// other.
    #[test]
    fn the_grant_is_the_two_commands_to_the_hosts_page_only() {
        let toml = include_str!("../permissions/capture.toml");
        let allow: Vec<&str> = toml
            .lines()
            .filter(|l| l.trim_start().starts_with("commands.allow"))
            .collect();
        assert_eq!(
            allow,
            vec![r#"commands.allow = ["capture_available", "capture_region"]"#]
        );
        assert!(toml.contains(r#"identifier = "allow-capture""#));
        assert!(!toml.contains("commands.deny"));

        let cap: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/capture.json")).unwrap();
        assert_eq!(cap["windows"], serde_json::json!(["main"]));
        assert!(cap.get("webviews").is_none());
        assert_eq!(cap["permissions"], serde_json::json!(["allow-capture"]));
        let urls: Vec<tauri::Url> = cap["remote"]["urls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| url(u.as_str().unwrap()))
            .collect();
        // The bundled host's two spellings, and no checkout port in a release.
        assert_eq!(urls.len(), 2);
        assert!(urls.iter().all(|u| u.port() == Some(4170)));
        for u in &urls {
            assert!(host_origin(u, None), "{u}");
        }
        // Every other capability file, whatever it is called: none grants capture.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities");
        let mut others = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.file_name() == Some("capture.json".as_ref()) {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(
                !text.contains("allow-capture"),
                "{} also grants capture",
                path.display()
            );
            assert!(
                !text.contains("capture_"),
                "{} names a capture command",
                path.display()
            );
            others += 1;
        }
        assert!(
            others >= 3,
            "read {others} other capability files in {}",
            dir.display()
        );
    }

    /// The commands are registered, and the runtime grant names the same permission.
    #[test]
    fn the_commands_are_registered() {
        let lib = include_str!("lib.rs");
        assert!(lib.contains("capture::capture_available"));
        assert!(lib.contains("capture::capture_region"));
        assert!(lib.contains("capture::serve_on(page_port)"));
        assert!(lib.contains(
            r#"grant_commands_to(app, page_port, "capture-configured-port", &["allow-capture"])"#
        ));
    }
}
