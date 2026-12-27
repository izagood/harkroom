//! 화면 쪽 스크롤 위치 읽기와 어긋남 진단 기록(`src/lib/scrollResync.ts`·`scrollSyncProbe.ts` 의 짝).
//!
//! WKWebView 는 스크롤 위치를 화면 쪽과 웹 쪽에 따로 들고 있고, 둘이 갈리면 보이는 줄과 눌리는 줄이 달라진다.
//! 웹 쪽(`scrollTop`)만 보는 JS 로는 갈렸는지 알 수 없어 화면 쪽 값을 여기서 읽는다.
//!
//! - 읽는 길은 비공개 `_scrollingTreeAsText` 하나다. **없거나 모양이 바뀌면 `None`** 이고, 화면은 기록만 건너뛴다.
//!   원문은 이 함수 밖으로 나가지 않는다 — 숫자 하나만 꺼내고 버린다.
//! - 기록에는 숫자와 아래 열거형의 이름만 들어간다. 대화·채널 이름은 받을 칸이 없다.
//! - 파일은 앱 로그 폴더(macOS `~/Library/Logs/<앱 id>/scroll-sync.jsonl`)에만 두고, 차면 한 벌만 돌려 둔다.

use std::io::Write as _;
use std::path::Path;
use std::sync::Mutex;

use tauri::Manager as _;

const FILE: &str = "scroll-sync.jsonl";
const OLD_FILE: &str = "scroll-sync.1.jsonl";
/// 한 줄이 약 200바이트라 멈춤 2,500번쯤이다. 앞 벌까지 합쳐 1MiB 를 넘지 않는다.
const MAX_BYTES: u64 = 512 * 1024;

#[derive(serde::Deserialize, serde::Serialize, Clone, Copy, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Pane {
    Channel,
    Thread,
}

/// `scrollTop` 을 쓴 곳(`ScrollWriter` 와 같은 값). 모르는 이름은 역직렬화에서 거절된다.
#[derive(serde::Deserialize, serde::Serialize, Clone, Copy, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Writer {
    RestoreAnchor,
    ScrollToBottom,
    Virtualizer,
    HoldTopRow,
}

#[derive(serde::Deserialize, Clone, Copy, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Entry {
    pane: Pane,
    writer: Option<Writer>,
    resynced: bool,
    web_before: f64,
    ui_before: f64,
    web_after: Option<f64>,
    ui_after: Option<f64>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Line {
    /// 유닉스 시각(ms).
    at: u64,
    pane: Pane,
    writer: Option<Writer>,
    resynced: bool,
    web_before: f64,
    ui_before: f64,
    /// 화면 − 웹(CSS px). 0 이 아니면 그만큼 다른 줄이 눌린다.
    diff_before: f64,
    web_after: Option<f64>,
    ui_after: Option<f64>,
    diff_after: Option<f64>,
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn to_line(e: Entry, at: u64) -> Line {
    Line {
        at,
        pane: e.pane,
        writer: e.writer,
        resynced: e.resynced,
        web_before: round1(e.web_before),
        ui_before: round1(e.ui_before),
        diff_before: round1(e.ui_before - e.web_before),
        web_after: e.web_after.map(round1),
        ui_after: e.ui_after.map(round1),
        diff_after: e.ui_after.zip(e.web_after).map(|(u, w)| round1(u - w)),
    }
}

/// `(이름 width=W height=H)` 의 두 수.
fn size_of(line: &str, name: &str) -> Option<(f64, f64)> {
    let rest = line.trim_start().strip_prefix('(')?.strip_prefix(name)?;
    let (_, rest) = rest.split_once("width=")?;
    let (w, rest) = rest.split_once(" height=")?;
    Some((w.parse().ok()?, rest.trim_end_matches(')').parse().ok()?))
}

/// `(이름 (X,Y))` 의 Y.
fn y_of(line: &str, name: &str) -> Option<f64> {
    let rest = line.trim_start().strip_prefix('(')?.strip_prefix(name)?;
    let (_, y) = rest.trim().trim_matches(|c| c == '(' || c == ')').split_once(',')?;
    y.parse().ok()
}

/// 스크롤 트리에서 이 크기(CSS px)의 상자가 화면에 그려진 세로 위치(CSS px).
/// 같은 크기의 상자가 둘이면 어느 쪽인지 모르므로 `None` 이다.
fn ui_top(tree: &str, zoom: f64, width: f64, height: f64, content: f64) -> Option<f64> {
    if !(zoom.is_finite() && zoom > 0.0) {
        return None;
    }
    // CSS px 는 반올림된 정수라 배율을 곱하면 1~2pt 까지 어긋난다.
    let near = |pt: f64, css: f64| (pt - css * zoom).abs() <= 2.0;
    let mut found = None;
    for node in tree.split("(overflow scrolling node").skip(1) {
        let (mut area, mut total, mut committed, mut position) = (None, None, None, None);
        for line in node.lines() {
            area = area.or_else(|| size_of(line, "scrollable area size"));
            total = total.or_else(|| size_of(line, "total content size"));
            committed = committed.or_else(|| y_of(line, "last committed scroll position"));
            position = position.or_else(|| y_of(line, "scroll position"));
        }
        let (Some((w, h)), Some((_, c))) = (area, total) else { continue };
        if !(near(w, width) && near(h, height) && near(c, content)) {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(position.or(committed)? / zoom);
    }
    found
}

/// 부른 웹뷰의 스크롤 트리 글과 배율. 메인 스레드에서만 부른다.
#[cfg(target_os = "macos")]
fn tree_of(webview: *mut std::ffi::c_void) -> Option<(String, f64)> {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{msg_send, sel};
    use objc2_foundation::NSString;

    let view = webview as *mut AnyObject;
    if view.is_null() {
        return None;
    }
    unsafe {
        let has: Bool = msg_send![view, respondsToSelector: sel!(_scrollingTreeAsText)];
        if !has.as_bool() {
            return None;
        }
        let text: *mut NSString = msg_send![view, _scrollingTreeAsText];
        let zoom: f64 = msg_send![view, pageZoom];
        text.as_ref().map(|t| (t.to_string(), zoom))
    }
}

/// 이 크기의 스크롤 상자가 **화면에 그려진** 위치(CSS px). macOS 가 아니거나 못 읽으면 `None`.
#[tauri::command]
pub async fn scroll_sync_read(webview: tauri::WebviewWindow, width: f64, height: f64, content_height: f64) -> Option<f64> {
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        webview
            .with_webview(move |w| {
                let _ = tx.send(tree_of(w.inner()).and_then(|(tree, zoom)| ui_top(&tree, zoom, width, height, content_height)));
            })
            .ok()?;
        tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(std::time::Duration::from_secs(1)).ok().flatten())
            .await
            .ok()
            .flatten()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (webview, width, height, content_height, ui_top as fn(&str, f64, f64, f64, f64) -> Option<f64>);
        None
    }
}

fn append(dir: &Path, line: &Line) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(FILE);
    if std::fs::metadata(&path).map(|m| m.len() >= MAX_BYTES).unwrap_or(false) {
        std::fs::rename(&path, dir.join(OLD_FILE))?;
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
    writeln!(f, "{}", serde_json::to_string(line)?)
}

/// 멈춤 한 번을 이 기기의 로그 폴더에 적는다. 못 적어도 화면 일은 그대로다.
#[tauri::command]
pub async fn scroll_sync_log(app: tauri::AppHandle, entry: Entry) {
    static LOCK: Mutex<()> = Mutex::new(());
    let Ok(dir) = app.path().app_log_dir() else { return };
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Err(e) = append(&dir, &to_line(entry, at)) {
        eprintln!("[scroll-sync] 기록하지 못했다: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 실제 WKWebView(macOS 26)에서 읽은 모양. 배율 0.9.
    const TREE: &str = "(scrolling tree
  (frame scrolling node
    (scrollable area size width=1000 height=600)
    (total content size width=1000 height=600)
    (last committed scroll position (0,0))
    (overflow scrolling node
      (scrollable area size width=550 height=600)
      (total content size width=550 height=4500)
      (last committed scroll position (0,630))
      (scroll position (0,675))
      (scrollable area parameters
        (allows vertical scrolling 1)))
    (overflow scrolling node
      (scrollable area size width=270 height=600)
      (total content size width=270 height=2700)
      (last committed scroll position (0,90)))))";

    #[test]
    fn 크기가_맞는_상자의_화면_위치를_배율을_걷어_읽는다() {
        assert_eq!(ui_top(TREE, 0.9, 611.0, 667.0, 5000.0), Some(750.0));
        // 화면이 따로 움직인 적이 없으면 마지막으로 받은 값이 곧 화면 값이다.
        assert_eq!(ui_top(TREE, 0.9, 300.0, 667.0, 3000.0), Some(100.0));
    }

    #[test]
    fn 못_찾거나_둘이거나_모양이_다르면_없음() {
        assert_eq!(ui_top(TREE, 0.9, 400.0, 667.0, 5000.0), None);
        assert_eq!(ui_top(&format!("{TREE}{TREE}"), 0.9, 611.0, 667.0, 5000.0), None);
        assert_eq!(ui_top("", 1.0, 1.0, 1.0, 1.0), None);
        assert_eq!(ui_top("(overflow scrolling node (new format))", 1.0, 1.0, 1.0, 1.0), None);
        assert_eq!(ui_top(TREE, 0.0, 611.0, 667.0, 5000.0), None);
    }

    #[test]
    fn 기록에는_숫자와_정해진_이름만_들어간다() {
        let ok = serde_json::json!({ "pane": "channel", "writer": "restoreAnchor", "resynced": true,
            "webBefore": 20802, "uiBefore": 20727, "webAfter": 20802, "uiAfter": 20802 });
        let line = serde_json::to_value(to_line(serde_json::from_value(ok.clone()).unwrap(), 7)).unwrap();
        assert_eq!(line["diffBefore"], -75.0);
        assert_eq!(line["diffAfter"], 0.0);
        assert_eq!(line["writer"], "restoreAnchor");
        for (key, bad) in [("writer", "대화 내용"), ("pane", "#general"), ("webBefore", "글")] {
            let mut v = ok.clone();
            v[key] = bad.into();
            assert!(serde_json::from_value::<Entry>(v).is_err(), "{key}");
        }
        let mut extra = ok;
        extra["body"] = "글".into();
        assert!(serde_json::from_value::<Entry>(extra).is_err());
    }

    #[test]
    fn 파일이_차면_앞_벌_하나만_남기고_돌린다() {
        let dir = std::env::temp_dir().join(format!("hk-scroll-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), vec![b'x'; MAX_BYTES as usize]).unwrap();
        let entry = Entry { pane: Pane::Thread, writer: None, resynced: false, web_before: 1.0, ui_before: 1.0, web_after: None, ui_after: None };
        append(&dir, &to_line(entry, 1)).unwrap();
        assert_eq!(std::fs::metadata(dir.join(OLD_FILE)).unwrap().len(), MAX_BYTES);
        let now = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert_eq!(now.lines().count(), 1);
        assert!(now.contains("\"pane\":\"thread\""));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
