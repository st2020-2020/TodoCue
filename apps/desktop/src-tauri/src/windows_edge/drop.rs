//! Files, links and text dropped on the capsule become a task for today, by the same rules as in
//! the panel (`dropIn.ts`). Several lines of text go to the panel's review page.
use super::{model::Held, Request};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    cell::Cell,
    path::{Path, PathBuf},
};
use windows::{
    core::{implement, Ref, Result as ComResult},
    Win32::{
        Foundation::{HGLOBAL, HWND, POINTL},
        System::{
            Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL},
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{
                IDropTarget, IDropTarget_Impl, OleInitialize, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_HDROP,
                CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
            },
            SystemServices::MODIFIERKEYS_FLAGS,
        },
        UI::Shell::{DragQueryFileW, HDROP},
    },
};

const MAX_FILES: usize = 20;
const MAX_FILE: u64 = 10 * 1024 * 1024;
const MAX_TOTAL: u64 = 30 * 1024 * 1024;
/// More text than this is not a task.
const MAX_TEXT: usize = 100_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Dropped {
    Files(Vec<PathBuf>),
    Text(String),
}

pub type Refusal = (&'static str, &'static str);

/// A single web address, as browsers hand over a dragged link.
fn link(text: &str) -> Option<url::Url> {
    let text = text.trim();
    let web = text.get(..8).is_some_and(|start| start.eq_ignore_ascii_case("https://"))
        || text.get(..7).is_some_and(|start| start.eq_ignore_ascii_case("http://"));
    (web && !text.contains(char::is_whitespace)).then(|| url::Url::parse(text).ok()).flatten().filter(|url| url.host_str().is_some())
}

impl Dropped {
    pub fn held(&self) -> Held {
        match self {
            Self::Files(files) => Held::Files(files.len()),
            Self::Text(text) if link(text).is_some() => Held::Link,
            Self::Text(text) if text.trim().contains(['\n', '\r']) => Held::Lines,
            Self::Text(_) => Held::Text,
        }
    }

    /// The task to add. Reads the files, so not on the window's thread.
    pub fn request(&self, today: &str, english: bool) -> Result<Request, Refusal> {
        let mut body = match self {
            Self::Text(text) => match link(text) {
                Some(url) => {
                    let host = url.host_str().unwrap_or_default().trim_start_matches("www.");
                    let title = if english { format!("Look at {host}") } else { format!("看看 {host}") };
                    json!({ "title": title, "notes": text.trim() })
                }
                None => json!({ "title": text.trim().chars().take(500).collect::<String>() }),
            },
            Self::Files(files) => {
                let title = match files.as_slice() {
                    [file] => {
                        let name = file.file_stem().unwrap_or_default().to_string_lossy();
                        if english { format!("Go through “{name}”") } else { format!("处理「{name}」") }
                    }
                    _ if english => format!("Go through {} files", files.len()),
                    _ => format!("处理 {} 个文件", files.len()),
                };
                json!({ "title": title, "attachments": attachments(files)? })
            }
        };
        body["scheduledDate"] = json!(today);
        Ok(Request { method: "POST".into(), path: "/tasks".into(), body: Some(body), idempotency_key: None })
    }
}

fn attachments(files: &[PathBuf]) -> Result<Vec<Value>, Refusal> {
    if files.len() > MAX_FILES {
        return Err(("一个任务最多 20 个附件", "20 files at most"));
    }
    let unreadable = ("文件读不出来", "Can’t read that file");
    let mut total = 0;
    for file in files {
        let about = std::fs::metadata(file).map_err(|_| unreadable)?;
        if about.is_dir() {
            return Err(("不支持拖入文件夹", "Folders can’t be added"));
        }
        if about.len() > MAX_FILE {
            return Err(("单个文件不能超过 10 MB", "10 MB per file at most"));
        }
        total += about.len();
    }
    if total > MAX_TOTAL {
        return Err(("合计不能超过 30 MB", "30 MB in total at most"));
    }
    files.iter().map(|file| Ok(attachment(file, &std::fs::read(file).map_err(|_| unreadable)?))).collect()
}

fn attachment(file: &Path, data: &[u8]) -> Value {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let kind = match file.extension().and_then(|kind| kind.to_str()).unwrap_or_default().to_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "pdf" => Some("application/pdf"),
        "txt" | "md" | "log" => Some("text/plain"),
        _ => None,
    };
    let mut value = json!({ "name": name, "dataBase64": STANDARD.encode(data) });
    if let Some(kind) = kind {
        value["mediaType"] = json!(kind);
    }
    value
}

// ---- the system's side -------------------------------------------------------------------------

/// Told what is held over the window, `None` when it is taken away, and what was let go there.
pub trait Receiver {
    /// Whether it may be dropped here now.
    fn over(&self, held: Option<Held>) -> bool;
    fn dropped(&self, what: Dropped);
}

#[implement(IDropTarget)]
struct Target {
    receiver: Box<dyn Receiver>,
    held: Cell<Option<Held>>,
}

/// One format's memory, copied out by `read`.
fn global<T>(data: &IDataObject, format: u16, read: impl FnOnce(HGLOBAL) -> Option<T>) -> Option<T> {
    let wanted = FORMATETC {
        cfFormat: format,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    // SAFETY: the medium is asked for as global memory, read while we own it, then released.
    unsafe {
        let mut medium = data.GetData(&wanted).ok()?;
        let value = (medium.tymed == TYMED_HGLOBAL.0 as u32).then(|| read(medium.u.hGlobal)).flatten();
        ReleaseStgMedium(&mut medium);
        value
    }
}

fn read(data: &IDataObject) -> Option<Dropped> {
    let files = global(data, CF_HDROP.0, |memory| {
        let drop = HDROP(memory.0);
        // SAFETY: CF_HDROP memory is an HDROP; each name is read into a buffer of the length it asks for.
        let files: Vec<PathBuf> = unsafe {
            (0..DragQueryFileW(drop, u32::MAX, None))
                .map(|index| {
                    let mut name = vec![0; DragQueryFileW(drop, index, None) as usize + 1];
                    let length = DragQueryFileW(drop, index, Some(&mut name)) as usize;
                    PathBuf::from(<std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(&name[..length]))
                })
                .collect()
        };
        (!files.is_empty()).then_some(Dropped::Files(files))
    });
    files.or_else(|| {
        global(data, CF_UNICODETEXT.0, |memory| {
            // SAFETY: the memory is locked while it is read, and never read past its size.
            let text = unsafe {
                let start = GlobalLock(memory) as *const u16;
                if start.is_null() {
                    return None;
                }
                let units = std::slice::from_raw_parts(start, (GlobalSize(memory) / 2).min(MAX_TEXT));
                let end = units.iter().position(|unit| *unit == 0).unwrap_or(units.len());
                let text = String::from_utf16_lossy(&units[..end]);
                let _ = GlobalUnlock(memory);
                text
            };
            (!text.trim().is_empty()).then_some(Dropped::Text(text))
        })
    })
}

impl Target {
    fn answer(&self, effect: *mut DROPEFFECT) {
        let held = self.held.get();
        let taken = held.is_some() && self.receiver.over(held);
        // SAFETY: the caller passes a place for the answer.
        unsafe {
            if !effect.is_null() {
                *effect = if taken { DROPEFFECT_COPY } else { DROPEFFECT_NONE };
            }
        }
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, _at: &POINTL, effect: *mut DROPEFFECT) -> ComResult<()> {
        self.held.set(data.as_ref().and_then(read).map(|what| what.held()));
        self.answer(effect);
        Ok(())
    }
    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, _at: &POINTL, effect: *mut DROPEFFECT) -> ComResult<()> {
        self.answer(effect);
        Ok(())
    }
    fn DragLeave(&self) -> ComResult<()> {
        self.held.set(None);
        self.receiver.over(None);
        Ok(())
    }
    fn Drop(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, _at: &POINTL, effect: *mut DROPEFFECT) -> ComResult<()> {
        self.answer(effect);
        match data.as_ref().and_then(read).filter(|_| self.held.take().is_some()) {
            Some(what) => self.receiver.dropped(what),
            None => {
                self.receiver.over(None);
            }
        }
        Ok(())
    }
}

pub fn accept(window: HWND, receiver: Box<dyn Receiver>) {
    let target: IDropTarget = Target { receiver, held: Cell::new(None) }.into();
    // SAFETY: called on the window's own thread; the system keeps its own reference to the target.
    unsafe {
        // Already done by the WebView on this thread as a rule; doing it again does no harm.
        let _ = OleInitialize(None);
        if let Err(error) = RegisterDragDrop(window, &target) {
            eprintln!("Could not accept drops on the floating bar: {error}");
        }
    }
}

pub fn refuse(window: HWND) {
    // SAFETY: a window that was never registered only gets an error back.
    unsafe {
        let _ = RevokeDragDrop(window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Dropped {
        Dropped::Text(text.into())
    }

    #[test]
    fn text_and_links_become_tasks_by_the_panels_rules() {
        assert_eq!((text("写周报\n").held(), text("https://a.cn/x").held(), text("一\n二").held()), (Held::Text, Held::Link, Held::Lines));
        assert_eq!(text("看 https://a.cn/x 这篇").held(), Held::Text);
        let body = |what: Dropped, english| what.request("2027-01-13", english).unwrap().body.unwrap();
        assert_eq!(body(text("  写周报 "), false), json!({"title":"写周报","scheduledDate":"2027-01-13"}));
        assert_eq!(body(text("https://www.example.com/a?b=1"), false), json!({"title":"看看 example.com","notes":"https://www.example.com/a?b=1","scheduledDate":"2027-01-13"}));
        assert_eq!(body(text("https://www.example.com/"), true)["title"], "Look at example.com");
        assert_eq!(body(text(&"长".repeat(600)), false)["title"].as_str().unwrap().chars().count(), 500);
    }

    #[test]
    fn files_go_along_unless_they_are_too_many_or_too_big() {
        let folder = std::env::temp_dir().join(format!("todocue-drop-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (note, big) = (folder.join("说明 a.txt"), folder.join("big.bin"));
        std::fs::write(&note, "hello").unwrap();
        std::fs::File::create(&big).unwrap().set_len(MAX_FILE + 1).unwrap();
        let ask = |files: Vec<PathBuf>| Dropped::Files(files).request("2027-01-13", false);
        let body = ask(vec![note.clone()]).unwrap().body.unwrap();
        assert_eq!(body, json!({"title":"处理「说明 a」","attachments":[{"name":"说明 a.txt","dataBase64":"aGVsbG8=","mediaType":"text/plain"}],"scheduledDate":"2027-01-13"}));
        assert_eq!(ask(vec![note.clone(); 2]).unwrap().body.unwrap()["title"], "处理 2 个文件");
        assert!(ask(vec![big]).err().unwrap().0.contains("10 MB"));
        assert!(ask(vec![note.clone(); 21]).err().unwrap().0.contains("20"));
        assert!(ask(vec![folder.clone()]).err().unwrap().0.contains("文件夹"));
        assert!(ask(vec![folder.join("missing")]).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
