//! Recording a window to a video, for demos. GNOME's screen-cast portal
//! captures the window and hands codey a PipeWire stream, which GStreamer
//! encodes in a process of its own, so recording costs codey nothing per
//! frame. The demo pointer is drawn by codey, so it is in the video; the real
//! mouse is not. The first recording asks which window to share; the portal's
//! restore token is kept so later ones start without asking.

use crate::App;
use futures_channel::oneshot;
use gtk::gio;
use gtk::glib::{self, Variant, VariantDict};
use gtk::prelude::*;
use std::cell::Cell;
use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::rc::Rc;

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const DESKTOP: &str = "/org/freedesktop/portal/desktop";
const CAST: &str = "org.freedesktop.portal.ScreenCast";
const WINDOW: u32 = 2;
const CURSOR_HIDDEN: u32 = 1;
const PERSIST_UNTIL_REVOKED: u32 = 2;

pub struct Recorder {
    window: Option<gtk::Window>,
    bus: gio::DBusConnection,
    session: String,
    encoder: gio::Subprocess,
    path: String,
}

fn token_file() -> PathBuf {
    crate::demo::state_dir().join("screencast-token")
}

thread_local! {
    static SERIAL: Cell<u32> = const { Cell::new(0) };
}

fn handle_token() -> String {
    SERIAL.with(|s| {
        s.set(s.get() + 1);
        format!("codey{}_{}", std::process::id(), s.get())
    })
}

/// Call a portal method that answers through a Request object, and wait for
/// that answer. `options` gets the handle token added.
async fn request(bus: &gio::DBusConnection, method: &str, head: Vec<Variant>, options: VariantDict) -> Result<VariantDict, String> {
    let token = handle_token();
    let sender = bus.unique_name().ok_or("no D-Bus name")?;
    let path = format!("{DESKTOP}/request/{}/{token}", sender.trim_start_matches(':').replace('.', "_"));
    let (tx, rx) = oneshot::channel::<(u32, VariantDict)>();
    let tx = std::cell::RefCell::new(Some(tx));
    let _sub = bus.subscribe_to_signal(Some(PORTAL), Some("org.freedesktop.portal.Request"), Some("Response"), Some(&path), None, gio::DBusSignalFlags::NONE, move |sig| {
        let Some((code, results)) = sig.parameters.get::<(u32, VariantDict)>() else { return };
        if let Some(tx) = tx.borrow_mut().take() {
            let _ = tx.send((code, results));
        }
    });
    options.insert("handle_token", &token);
    let mut args = head;
    args.push(options.end());
    bus.call_future(Some(PORTAL), DESKTOP, CAST, method, Some(&Variant::tuple_from_iter(args)), None, gio::DBusCallFlags::NONE, -1)
        .await
        .map_err(|e| format!("{method}: {e}"))?;
    let (code, results) = rx.await.map_err(|_| format!("{method}: no answer"))?;
    match code {
        0 => Ok(results),
        1 => Err("the window choice was cancelled".into()),
        _ => Err(format!("{method} failed")),
    }
}

async fn start(path: String, fps: u32) -> Result<Recorder, String> {
    let bus = gio::bus_get_future(gio::BusType::Session).await.map_err(|e| e.to_string())?;
    let opts = VariantDict::new(None);
    opts.insert("session_handle_token", handle_token());
    let session: String = request(&bus, "CreateSession", vec![], opts)
        .await?
        .lookup("session_handle")
        .ok()
        .flatten()
        .ok_or("no session")?;
    let session_path = glib::variant::ObjectPath::try_from(session.clone()).map_err(|e| e.to_string())?;
    let opts = VariantDict::new(None);
    opts.insert("types", WINDOW);
    opts.insert("multiple", false);
    opts.insert("cursor_mode", CURSOR_HIDDEN);
    opts.insert("persist_mode", PERSIST_UNTIL_REVOKED);
    if let Ok(token) = std::fs::read_to_string(token_file()) {
        opts.insert("restore_token", token.trim());
    }
    request(&bus, "SelectSources", vec![session_path.to_variant()], opts).await?;
    let started = request(&bus, "Start", vec![session_path.to_variant(), "".to_variant()], VariantDict::new(None)).await?;
    if let Ok(Some(token)) = started.lookup::<String>("restore_token") {
        let _ = std::fs::create_dir_all(crate::demo::state_dir());
        let _ = std::fs::write(token_file(), token);
    }
    let streams: Vec<(u32, VariantDict)> = started.lookup("streams").ok().flatten().ok_or("no stream")?;
    let node = streams.first().ok_or("no stream")?.0;
    let opened = bus
        .call_with_unix_fd_list_future(
            Some(PORTAL),
            DESKTOP,
            CAST,
            "OpenPipeWireRemote",
            Some(&Variant::tuple_from_iter([session_path.to_variant(), VariantDict::new(None).end()])),
            None,
            gio::DBusCallFlags::NONE,
            -1,
            None::<&gio::UnixFDList>,
        )
        .await
        .map_err(|e| format!("OpenPipeWireRemote: {e}"))?;
    let fd = opened.1.ok_or("no PipeWire connection")?.get(0).map_err(|e| e.to_string())?;
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::STDOUT_SILENCE);
    launcher.take_fd(fd, unsafe { BorrowedFd::borrow_raw(3) });
    let pipeline = format!(
        "pipewiresrc fd=3 path={node} do-timestamp=true keepalive-time=1000 ! videoconvert ! videorate ! \
         video/x-raw,framerate={fps}/1 ! videoscale ! video/x-raw,format=I420 ! x264enc speed-preset=ultrafast pass=quant quantizer=14 ! \
         h264parse ! mp4mux faststart=true ! filesink location={path}.raw.mp4"
    );
    let mut argv: Vec<&str> = vec!["gst-launch-1.0", "-q", "-e"];
    argv.extend(pipeline.split_whitespace());
    let argv: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
    let encoder = launcher.spawn(&argv).map_err(|e| format!("gst-launch-1.0: {e}"))?;
    Ok(Recorder { window: None, bus, session, encoder, path })
}

/// GNOME streams a window inside a buffer the size of the monitor, with its
/// shadow and the rest black; cut the video down to the window. The window's
/// dark edges are too close to its shadow to find them by brightness, so the
/// detected area only gives the centre, and the size is the window's own.
async fn crop(path: &str, size: Option<(i32, i32)>) -> Result<(), String> {
    let raw = format!("{path}.raw.mp4");
    let detect = gio::Subprocess::newv(
        &["ffmpeg", "-hide_banner", "-i", &raw, "-vf", "cropdetect=limit=24:round=2:reset=1", "-f", "null", "-"].map(std::ffi::OsStr::new),
        gio::SubprocessFlags::STDERR_PIPE,
    )
    .map_err(|e| format!("ffmpeg: {e}"))?;
    let (_, err) = detect.communicate_utf8_future(None).await.map_err(|e| e.to_string())?;
    let log = err.map(|e| e.to_string()).unwrap_or_default();
    let found = log.rsplit("crop=").next().and_then(|s| s.split_whitespace().next()).filter(|_| log.contains("crop=")).ok_or("can't find the window in the video")?;
    let area = match (size, found.split(':').map(|n| n.parse::<i32>()).collect::<Result<Vec<_>, _>>()) {
        (Some((w, h)), Ok(v)) if v.len() == 4 => {
            let (w, h) = (w & !1, h & !1);
            let (cx, cy) = (v[2] + v[0] / 2, v[3] + v[1] / 2);
            format!("{w}:{h}:{}:{}", (cx - w / 2).max(0), (cy - h / 2).max(0))
        }
        _ => found.to_string(),
    };
    let encode = gio::Subprocess::newv(
        &["ffmpeg", "-y", "-loglevel", "error", "-i", &raw, "-vf", &format!("crop={area}"), "-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt", "yuv420p", "-movflags", "+faststart", path]
            .map(std::ffi::OsStr::new),
        gio::SubprocessFlags::NONE,
    )
    .map_err(|e| format!("ffmpeg: {e}"))?;
    encode.wait_check_future().await.map_err(|e| format!("ffmpeg: {e}"))?;
    let _ = std::fs::remove_file(&raw);
    Ok(())
}

impl App {
    pub(crate) fn record_start(self: &Rc<Self>, window: Option<gtk::Window>, path: &str, fps: u32, done: impl FnOnce(Result<String, String>) + 'static) {
        if self.recorder.borrow().is_some() {
            return done(Err("already recording".into()));
        }
        if path.contains(char::is_whitespace) {
            return done(Err("the video's path can't contain spaces".into()));
        }
        let app = self.clone();
        let path = path.to_string();
        glib::spawn_future_local(async move {
            match start(path.clone(), fps).await {
                Ok(mut rec) => {
                    rec.window = window;
                    *app.recorder.borrow_mut() = Some(rec);
                    done(Ok(format!("recording at {fps} fps to {path}")))
                }
                Err(e) => done(Err(e)),
            }
        });
    }

    pub(crate) fn record_stop(&self, done: impl FnOnce(Result<String, String>) + 'static) {
        let Some(rec) = self.recorder.borrow_mut().take() else { return done(Err("not recording".into())) };
        rec.encoder.send_signal(libc::SIGINT);
        glib::spawn_future_local(async move {
            let res = rec.encoder.wait_check_future().await;
            let _ = rec
                .bus
                .call_future(Some(PORTAL), &rec.session, "org.freedesktop.portal.Session", "Close", None, None, gio::DBusCallFlags::NONE, -1)
                .await;
            if let Err(e) = res {
                return done(Err(format!("the encoder failed: {e}")));
            }
            let size = rec.window.as_ref().map(|w| (w.width() * w.scale_factor(), w.height() * w.scale_factor()));
            done(crop(&rec.path, size).await.map(|()| format!("saved {}", rec.path)))
        });
    }
}
