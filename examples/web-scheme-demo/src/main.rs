//! A manual test of web views serving the app's URL schemes (`url_scheme`):
//! `cargo run -p web-scheme-demo` on macOS, Windows or Linux, with
//! `RUST_LOG=info` to see the handler's log.
//!
//! Two web views appear together and serve `demo:`:
//! - A: inline HTML with an `https` base URL (a real origin);
//! - B: inline HTML without one (an opaque origin).
//!
//! Each page loads images answered on the main thread, from another thread
//! after a delay and failed, and `fetch`es a 40 MiB resource (checking its
//! length, type and checksum), a failed one and one that is never answered
//! until the page goes ("Reload pages" cancels it). "Add a late web view"
//! shows a third web view with a scheme of its own, `late:`, made after the
//! others: on Windows its scheme was not registered with the first ones.

use std::{
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use nsh_base::button;
use nsh_core::{
    element::desktop::window as app_window,
    prelude::*,
    web_resource::{WebResource, WebResourceRequest},
};

#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

/// The size of `demo:big`.
const BIG_LEN: usize = 40 * 1024 * 1024;

/// Requests of `demo:hang` cancelled before an answer (the page went).
static CANCELLED: AtomicUsize = AtomicUsize::new(0);
/// Requests of `demo:hang` still unanswered after 30 s (never cancelled).
static NOT_CANCELLED: AtomicUsize = AtomicUsize::new(0);

/// `demo:big`'s bytes, made once and shared by every answer (no copy).
fn big() -> &'static Arc<[u8]> {
    static BIG: OnceLock<Arc<[u8]>> = OnceLock::new();
    BIG.get_or_init(|| {
        (0..BIG_LEN)
            .map(|i| (i.wrapping_mul(31) + 7) as u8)
            .collect()
    })
}

/// The checksum the pages compute over `demo:big`: the bytes' sum mod 2³².
fn big_sum() -> u32 {
    big().iter().fold(0u32, |s, &b| s.wrapping_add(b as u32))
}

fn svg(color: &str, label: &str) -> Vec<u8> {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="40"><rect width="120" height="40" rx="8" fill="{color}"/><text x="60" y="26" font-family="sans-serif" font-size="14" fill="white" text-anchor="middle">{label}</text></svg>"#
    )
    .into_bytes()
}

/// Answers `demo:` requests. Called on the main thread.
fn serve(request: WebResourceRequest) {
    log::info!("demo: {} {}", request.method(), request.url());
    let path = request.url().trim_start_matches("demo:").to_owned();
    match path.as_str() {
        // Answered at once, on the main thread.
        "sync.svg" => request.respond(WebResource::new(
            "image/svg+xml",
            svg("#2e7d32", "main thread"),
        )),
        // Answered from another thread after a delay.
        "slow.svg" => {
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(500));
                request.respond(WebResource::new(
                    "image/svg+xml",
                    svg("#1565c0", "other thread"),
                ));
            });
        }
        "big" => {
            thread::spawn(move || {
                request.respond(WebResource::new("application/octet-stream", big().clone()));
            });
        }
        // Never answered until the page goes (or 30 s pass).
        "hang" => {
            thread::spawn(move || {
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(30) {
                    if request.is_cancelled() {
                        CANCELLED.fetch_add(1, Ordering::Relaxed);
                        log::info!("demo: demo:hang cancelled after {:?}", start.elapsed());
                        return;
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                NOT_CANCELLED.fetch_add(1, Ordering::Relaxed);
                log::warn!("demo: demo:hang was never cancelled");
                request.fail();
            });
        }
        // Everything else fails (`missing`).
        _ => request.fail(),
    }
}

/// Answers `late:` requests.
fn serve_late(request: WebResourceRequest) {
    log::info!("late: {} {}", request.method(), request.url());
    request.respond(WebResource::new(
        "image/svg+xml",
        svg("#6a1b9a", "late scheme"),
    ));
}

/// The test page of web view `name`, reporting each result with
/// `window.nsh.postMessage`.
fn page(name: &str) -> String {
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src demo: late:; connect-src demo:; style-src 'unsafe-inline'; script-src 'unsafe-inline'">
<style>body {{ font: 13px system-ui, sans-serif; margin: 8px; }} img {{ margin-right: 6px; vertical-align: middle; }}</style>
</head><body>
<b>{name}</b> <span id="origin"></span><br>
<img id="sync" src="demo:sync.svg"><img id="slow" src="demo:slow.svg"><img id="missing" src="demo:missing" alt="missing">
<script>
const name = {name:?};
const say = (msg) => window.nsh.postMessage(name + " " + msg);
document.getElementById("origin").textContent = "origin: " + self.origin;
for (const id of ["sync", "slow", "missing"]) {{
  const img = document.getElementById(id);
  const t0 = performance.now();
  img.onload = () => say("img " + id + ": loaded in " + Math.round(performance.now() - t0) + " ms");
  img.onerror = () => say("img " + id + ": error");
}}
(async () => {{
  try {{
    const t0 = performance.now();
    const res = await fetch("demo:big");
    const bytes = new Uint8Array(await res.arrayBuffer());
    let sum = 0;
    for (let i = 0; i < bytes.length; i++) sum = (sum + bytes[i]) >>> 0;
    say("fetch big: status " + res.status + ", " + bytes.length + " bytes, type " + res.headers.get("content-type")
      + ", length header " + res.headers.get("content-length") + ", sum " + sum + ", " + Math.round(performance.now() - t0) + " ms");
  }} catch (e) {{ say("fetch big: rejected (" + e + ")"); }}
  try {{
    const res = await fetch("demo:missing");
    say("fetch missing: status " + res.status + ", ok " + res.ok);
  }} catch (e) {{ say("fetch missing: rejected (" + e + ")"); }}
}})();
fetch("demo:hang").then(r => say("fetch hang: status " + r.status), e => say("fetch hang: rejected (" + e + ")"));
</script></body></html>"#
    )
}

/// The late web view's page.
fn late_page() -> String {
    r#"<!doctype html><html><body style="font: 13px system-ui, sans-serif; margin: 8px">
<b>C (late)</b> <img id="late" src="late:x.svg">
<script>
const img = document.getElementById("late");
img.onload = () => window.nsh.postMessage("C img late: loaded");
img.onerror = () => window.nsh.postMessage("C img late: error");
</script></body></html>"#
        .to_owned()
}

#[component]
fn App() -> impl IntoElement {
    let results = signal(Vec::<String>::new());
    let counters = signal(String::new());
    let late = signal(false);
    let web_a = element_ref();
    let web_b = element_ref();
    let report = move |data: &str| results.update(|r| r.push(data.to_owned()));
    let content = move || {
        view()
            .flex_1()
            .flex_col()
            .gap(px(8.0))
            .p_3()
            .child(text(SharedString::from(format!(
                "Expected checksum of demo:big: {} bytes, sum {}. Windows: B's fetches fail (opaque origin), failures are status 404, C's image fails (late scheme).",
                BIG_LEN,
                big_sum()
            ))))
            .child(
                view()
                    .flex_row()
                    .gap(px(8.0))
                    .child(button().on_press(move |_: &()| {
                        results.set(Vec::new());
                        web_a.reload();
                        web_b.reload();
                    }).child(text("Reload pages")))
                    .child(button().on_press(move |_: &()| late.set(true)).child(text("Add a late web view")))
                    .child(button().on_press(move |_: &()| {
                        counters.set(format!(
                            "demo:hang cancelled {}, never cancelled {}",
                            CANCELLED.load(Ordering::Relaxed),
                            NOT_CANCELLED.load(Ordering::Relaxed)
                        ));
                    }).child(text("Show counters"))),
            )
            .child(text(move || SharedString::from(counters.get())))
            .child(
                view()
                    .flex_row()
                    .gap(px(8.0))
                    .h(px(160.0))
                    .child(
                        web_view_html(page("A (https base URL)"), Some("https://demo.invalid/"))
                            .url_scheme("demo", serve)
                            .element_ref(&web_a)
                            .flex_1()
                            .on_message(report),
                    )
                    .child(
                        web_view_html(page("B (no base URL)"), None)
                            .url_scheme("demo", serve)
                            .element_ref(&web_b)
                            .flex_1()
                            .on_message(report),
                    ),
            )
            .child(when(move || late.get(), move || {
                web_view_html(late_page(), None)
                    .url_scheme("late", serve_late)
                    .h(px(60.0))
                    .on_message(report)
            }))
            .child(
                scroll().flex_1().child(text(move || {
                    SharedString::from(results.with(|r| r.join("\n")))
                })),
            )
    };
    app_window().id("main").content(content)
}

fn main() -> impl std::process::Termination {
    env_logger::init();
    // Made before the window, so the first answer is not delayed by it.
    big();
    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<App>()),
        platform::AppOptions {
            title: "URL scheme demo".to_owned(),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            app_id: "com.example.webschemedemo".to_owned(),
            size: (960, 720),
            ..Default::default()
        },
    )
}
