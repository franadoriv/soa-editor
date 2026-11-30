//! The Script workspace's text editor on Windows: Monaco, the editor of Visual Studio Code, in a WebView2 view (wry)
//! that is a child of the editor's window, placed over the document's area and hidden while an egui menu,
//! dialog or window would be under it. The page (`web/editor.html`, `web/editor.js`) is built into the
//! program; Monaco's files are read from build/monaco/<version>/ (`fetch_monaco.py`). The page and the
//! editor talk by JSON messages: the page sends the text as it is typed and asks what the editor knows of
//! the commands (`script_help.rs`); the editor sends the scripts, the lines the running scene ran and the
//! compile errors. Elsewhere, or without Monaco's files, the editor's own text editor is used.

use eframe::egui;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;

/// The Monaco release `fetch_monaco.py` downloads.
pub const VERSION: &str = "0.52.2";

/// Monaco's `min/` folder.
pub fn assets() -> PathBuf {
    crate::play::repository().join("build").join("monaco").join(VERSION).join("min")
}

/// Can the Script workspace use Monaco: on Windows, with its files fetched, unless SOA_EDITOR_TEXT asks for the
/// editor's own text editor.
pub fn available() -> bool {
    cfg!(windows) && std::env::var_os("SOA_EDITOR_TEXT").is_none() && assets().join("vs").join("loader.js").is_file()
}

/// A message of the page.
#[derive(Deserialize, Debug)]
#[serde(tag = "t", rename_all = "kebab-case")]
pub enum FromPage {
    Ready,
    /// The script's text as typed.
    Text { stem: String, text: String },
    /// A question about the text at a position (1-based line; column in UTF-16 units, as Monaco counts).
    Ask { id: u64, kind: String, stem: String, line: usize, col: usize },
    /// A key the page took: save, save-all, play, stop, close, next.
    Key { key: String, stem: Option<String> },
    /// Show the scene of the script, with an object selected.
    Scene { stem: String, object: Option<u32> },
    /// The text got the keyboard.
    Focus { stem: String },
    /// Something for the Output: an error in the page, its size.
    Log { text: String },
}

/// The character index of a position the page gives.
pub fn char_index(text: &str, line: usize, col: usize) -> usize {
    let mut index = 0;
    for (k, l) in text.split('\n').enumerate() {
        if k + 1 == line {
            let mut units = 0;
            for (n, c) in l.chars().enumerate() {
                if units + 1 >= col {
                    return index + n;
                }
                units += c.len_utf16();
            }
            return index + l.chars().count();
        }
        index += l.chars().count() + 1;
    }
    index
}

#[cfg(windows)]
mod view {
    use super::*;
    use std::borrow::Cow;
    use std::sync::mpsc;
    use wry::WebViewBuilderExtWindows;
    use wry::dpi::{PhysicalPosition, PhysicalSize};
    use wry::http::{Request, Response};

    pub struct Monaco {
        view: wry::WebView,
        rx: mpsc::Receiver<String>,
        ready: bool,
        /// Scripts to run once the page is loaded.
        queue: Vec<String>,
        placed: Option<egui::Rect>,
        visible: bool,
        /// The script the page shows, and every script's text as the page has it.
        pub shown: Option<String>,
        pub texts: HashMap<String, String>,
        /// What was last sent of each kind for each script, so that the same is not sent again.
        last: HashMap<(String, &'static str), String>,
    }

    fn file(path: &str) -> Response<Cow<'static, [u8]>> {
        let (body, kind): (Option<Cow<'static, [u8]>>, &str) = match path {
            "/" | "/index.html" => (Some(Cow::Borrowed(include_str!("../web/editor.html").as_bytes())), "text/html"),
            "/editor.js" => (Some(Cow::Borrowed(include_str!("../web/editor.js").as_bytes())), "text/javascript"),
            p if p.starts_with("/vs/") && !p.contains("..") => {
                let kind = match p.rsplit('.').next() {
                    Some("js") => "text/javascript",
                    Some("css") => "text/css",
                    Some("ttf") => "font/ttf",
                    Some("svg") => "image/svg+xml",
                    _ => "application/octet-stream",
                };
                (std::fs::read(assets().join(&p[1..])).ok().map(Cow::Owned), kind)
            }
            _ => (None, "text/plain"),
        };
        let builder = Response::builder().header("Content-Type", kind).header("Access-Control-Allow-Origin", "*");
        match body {
            Some(b) => builder.status(200).body(b).unwrap(),
            None => builder.status(404).body(Cow::Borrowed(&b""[..])).unwrap(),
        }
    }

    impl Monaco {
        pub fn new(window: &impl wry::raw_window_handle::HasWindowHandle, ctx: &egui::Context) -> Result<Monaco, String> {
            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            let view = wry::WebViewBuilder::new()
                .with_custom_protocol("soa".into(), |_, request: Request<Vec<u8>>| file(request.uri().path()))
                .with_ipc_handler(move |request: Request<String>| {
                    let _ = tx.send(request.into_body());
                    ctx.request_repaint();
                })
                .with_url("http://soa.localhost/index.html")
                .with_background_color((34, 34, 34, 255))
                .with_visible(false)
                .with_browser_accelerator_keys(false)
                .with_devtools(cfg!(debug_assertions))
                .with_bounds(wry::Rect { position: PhysicalPosition::new(0, 0).into(), size: PhysicalSize::new(16u32, 16u32).into() })
                .build_as_child(window)
                .map_err(|e| e.to_string())?;
            Ok(Monaco {
                view,
                rx,
                ready: false,
                queue: Vec::new(),
                placed: None,
                visible: false,
                shown: None,
                texts: HashMap::new(),
                last: HashMap::new(),
            })
        }

        /// Put the view over `rect` (points), or hide it.
        pub fn place(&mut self, rect: Option<egui::Rect>, pixels_per_point: f32) {
            if let Some(r) = rect
                && self.placed != Some(r)
            {
                let (x, y) = ((r.min.x * pixels_per_point).round() as i32, (r.min.y * pixels_per_point).round() as i32);
                let (w, h) = ((r.width() * pixels_per_point).round().max(1.0) as u32, (r.height() * pixels_per_point).round().max(1.0) as u32);
                let _ = self.view.set_bounds(wry::Rect { position: PhysicalPosition::new(x, y).into(), size: PhysicalSize::new(w, h).into() });
                if std::env::var_os("SOA_MONACO_DEBUG").is_some() {
                    eprintln!("monaco: placed at {x},{y} size {w}x{h} ({pixels_per_point} pixels per point); the view says {:?}", self.view.bounds());
                }
                self.placed = Some(r);
            }
            let visible = rect.is_some();
            if visible != self.visible {
                let _ = self.view.set_visible(visible);
                self.visible = visible;
                if !visible {
                    let _ = self.view.focus_parent();
                }
            }
        }

        /// Give the keyboard back to the egui window.
        pub fn release_focus(&self) {
            let _ = self.view.focus_parent();
        }

        pub fn send(&mut self, message: &Value) {
            let script = format!("window.soa && soa.receive({message})");
            if self.ready {
                let _ = self.view.evaluate_script(&script);
            } else {
                self.queue.push(script);
            }
        }

        /// Send a message of this kind for this script unless the same was sent last.
        pub fn send_changed(&mut self, stem: &str, kind: &'static str, message: Value) {
            let text = message.to_string();
            if self.last.get(&(stem.to_string(), kind)) != Some(&text) {
                self.send(&message);
                self.last.insert((stem.to_string(), kind), text);
            }
        }

        /// Show script `stem` with `text`: opened in the page the first time, its text replaced when the
        /// editor changed it.
        pub fn show(&mut self, stem: &str, text: &str) {
            let known = self.texts.get(stem).map(String::as_str);
            if self.shown.as_deref() != Some(stem) || known.is_none() {
                self.send(&serde_json::json!({ "t": "open", "stem": stem, "text": text }));
                self.shown = Some(stem.to_string());
                self.texts.insert(stem.to_string(), text.to_string());
            } else if known != Some(text) {
                self.send(&serde_json::json!({ "t": "replace", "stem": stem, "text": text }));
                self.texts.insert(stem.to_string(), text.to_string());
            }
        }

        /// What the page said since the last call.
        pub fn take(&mut self) -> Vec<FromPage> {
            let mut out = Vec::new();
            while let Ok(raw) = self.rx.try_recv() {
                match serde_json::from_str::<FromPage>(&raw) {
                    Ok(FromPage::Ready) => {
                        self.ready = true;
                        for s in std::mem::take(&mut self.queue) {
                            let _ = self.view.evaluate_script(&s);
                        }
                    }
                    Ok(FromPage::Text { stem, text }) => {
                        self.texts.insert(stem.clone(), text.clone());
                        out.push(FromPage::Text { stem, text });
                    }
                    Ok(m) => out.push(m),
                    Err(e) => eprintln!("monaco: a message the editor does not know ({e}): {raw}"),
                }
            }
            out
        }
    }
}

#[cfg(not(windows))]
mod view {
    use super::*;

    /// No web view here: `available` is false, and nothing makes one.
    pub struct Monaco {
        pub shown: Option<String>,
        pub texts: HashMap<String, String>,
    }

    impl Monaco {
        pub fn new<W>(_window: &W, _ctx: &egui::Context) -> Result<Monaco, String> {
            Err("Monaco runs on Windows only".into())
        }
        pub fn place(&mut self, _rect: Option<egui::Rect>, _pixels_per_point: f32) {}
        pub fn release_focus(&self) {}
        pub fn send(&mut self, _message: &Value) {}
        pub fn send_changed(&mut self, _stem: &str, _kind: &'static str, _message: Value) {}
        pub fn show(&mut self, _stem: &str, _text: &str) {}
        pub fn take(&mut self) -> Vec<FromPage> {
            Vec::new()
        }
    }
}

pub use view::Monaco;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_become_character_indices() {
        let text = "ab\ncdé\nfg";
        assert_eq!(char_index(text, 1, 1), 0);
        assert_eq!(char_index(text, 1, 3), 2);
        assert_eq!(char_index(text, 2, 1), 3);
        assert_eq!(char_index(text, 2, 4), 6);
        assert_eq!(char_index(text, 3, 2), 8);
        // a character outside the basic plane counts two units in the page
        assert_eq!(char_index("a😀b", 1, 4), 2);
    }
}
