#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::thread;
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    window::WindowBuilder,
};
use tiny_http::{Header, Method, Response, Server, StatusCode};
use uuid::Uuid;
use wry::WebViewBuilder;

const INDEX_HTML: &str = include_str!("../../../web/index.html");
const STYLES_CSS: &[u8] = include_bytes!("../../../web/styles.css");
const APP_JS: &[u8] = include_bytes!("../../../web/app.js");
const PDFJS_LIB: &[u8] = include_bytes!("../../../web/vendor/pdf.min.js");
const PDFJS_WORKER: &[u8] = include_bytes!("../../../web/vendor/pdf.worker.min.js");
const WASM_JS: &[u8] = include_bytes!("../../../web/pkg/pdfport_wasm.js");
const WASM_BIN: &[u8] = include_bytes!("../../../web/pkg/pdfport_wasm_bg.wasm");
const SAMPLE_PDF: &[u8] = include_bytes!("../../../fixtures/NestedFoldersUI.pdf");

fn main() -> wry::Result<()> {
    let token = Uuid::new_v4().to_string();
    let server = Server::http("127.0.0.1:0").expect("bind local embedded HTTP server");
    let port = server
        .server_addr()
        .to_ip()
        .expect("loopback IP address")
        .port();

    let server_token = token.clone();
    thread::spawn(move || serve_embedded_ui(server, server_token));

    let url = format!("http://127.0.0.1:{port}/");
    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("PdfPort — Adobe PDF Portfolio Studio")
        .with_inner_size(LogicalSize::new(1280.0, 820.0))
        .with_min_inner_size(LogicalSize::new(820.0, 560.0))
        .build(&event_loop)
        .expect("create desktop window");

    let init_script = format!("window.__PDFPORT_DESKTOP_TOKEN__ = {token:?};");
    let _webview = WebViewBuilder::new()
        .with_initialization_script(&init_script)
        .with_url(&url)
        .build(&window)?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
    });
}

fn serve_embedded_ui(server: Server, expected_token: String) {
    for mut request in server.incoming_requests() {
        let raw_url = request.url().to_string();
        let (path, query) = match raw_url.split_once('?') {
            Some((p, q)) => (p, q),
            None => (raw_url.as_str(), ""),
        };

        if *request.method() == Method::Post && path == "/__save" {
            let auth_ok = request.headers().iter().any(|h| {
                h.field.equiv("X-PdfPort-Token") && h.value.as_str() == expected_token
            });
            if !auth_ok {
                let _ = request.respond(Response::from_string("forbidden").with_status_code(StatusCode(403)));
                continue;
            }
            let filename = parse_query_param(query, "filename").unwrap_or_else(|| "Portfolio.pdf".into());
            let mut body = Vec::new();
            let _ = request.as_reader().read_to_end(&mut body);

            let saved = save_with_dialog(&filename, &body);
            let resp = match saved {
                Ok(Some(p)) => Response::from_string(p).with_status_code(StatusCode(200)),
                Ok(None) => Response::from_string("cancelled").with_status_code(StatusCode(204)),
                Err(e) => Response::from_string(e).with_status_code(StatusCode(500)),
            };
            let _ = request.respond(resp);
            continue;
        }

        let (bytes, content_type): (&[u8], &str) = match path {
            "/" | "/index.html" => (INDEX_HTML.as_bytes(), "text/html; charset=utf-8"),
            "/styles.css" => (STYLES_CSS, "text/css; charset=utf-8"),
            "/app.js" => (APP_JS, "application/javascript; charset=utf-8"),
            "/vendor/pdf.min.js" => (PDFJS_LIB, "application/javascript; charset=utf-8"),
            "/vendor/pdf.worker.min.js" => (PDFJS_WORKER, "application/javascript; charset=utf-8"),
            "/pkg/pdfport_wasm.js" => (WASM_JS, "application/javascript; charset=utf-8"),
            "/pkg/pdfport_wasm_bg.wasm" => (WASM_BIN, "application/wasm"),
            "/sample.pdf" => (SAMPLE_PDF, "application/pdf"),
            _ => {
                let _ = request.respond(Response::from_string("Not found").with_status_code(StatusCode(404)));
                continue;
            }
        };

        let header = Header::from_bytes("Content-Type", content_type).unwrap();
        let resp = Response::from_data(bytes).with_header(header);
        let _ = request.respond(resp);
    }
}

fn save_with_dialog(filename: &str, data: &[u8]) -> Result<Option<String>, String> {
    let mut dialog = rfd::FileDialog::new().set_file_name(filename);
    if filename.to_ascii_lowercase().ends_with(".pdf") {
        dialog = dialog.add_filter("PDF Document", &["pdf"]);
    }
    let Some(path) = dialog.save_file() else {
        return Ok(None);
    };
    std::fs::write(&path, data).map_err(|e| e.to_string())?;
    Ok(Some(path.display().to_string()))
}

fn parse_query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == key
        {
            return Some(percent_decode(v));
        }
    }
    None
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
