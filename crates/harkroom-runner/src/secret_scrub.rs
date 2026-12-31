//! 정본 `secretScrub.ts` — 턴 기록 가리기(비밀 보관소 D7, PR 3b). 마운트한 비밀·턴 열쇠의 값이 하네스 기록(claude 세션
//! jsonl·codex rollout·세션 디렉터리의 `tool-results`·`subagents`)에 남았으면 `***` 로 바꿔 쓴다.
//!
//! 한계(정본과 같다): 모델이 값을 출력했다면 그 값은 이미 모델 제공사에 갔다. 이것이 지키는 것은 이 머신의 디스크에
//! 남는 사본이다 — 백업·동기화·나중의 resume·다른 에이전트의 셸.
//!
//! 형태: 평문, **JSON 문자열 안의 평문**(jsonl 은 줄바꿈·따옴표를 이스케이프해 적는다), URL 인코딩
//! (`encodeURIComponent`), base64(표준·패딩 없음·url-safe). 여러 줄 값은 16자 이상 줄마다 따로 본다. 8바이트 미만 값은
//! 보지 않는다(짧은 값은 정상 글을 망가뜨린다).
//!
//! 쓰기: 심링크는 따라가지 않는다(파일·디렉터리 모두). 같은 디렉터리에 임시 파일을 `create_new` 로 쓰고 rename 한다 —
//! 도중에 죽어도 반쪽 파일이 남지 않는다. 원래 mode 를 지킨다(Windows: 임시 파일은 privfs 의 좁은 DACL, 읽기 전용
//! 표시는 rename 동안만 풀었다가 다시 건다). 깊이·파일 크기에 상한을 둔다.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};

/// 정본 `SCRUB_MIN_BYTES` — 이보다 짧은 값은 보지 않는다.
pub const SCRUB_MIN_BYTES: usize = 8;
const LINE_MIN_CHARS: usize = 16;
/// 정본 `SCRUB_MASK`.
pub const SCRUB_MASK: &str = "***";
/// 정본 `SCRUB_MAX_DEPTH` — claude 세션 디렉터리는 `tool-results/`·`subagents/` 한두 단이다.
pub const SCRUB_MAX_DEPTH: usize = 4;
/// 정본 `SCRUB_MAX_FILE_BYTES` — 이보다 큰 파일은 통째로 메모리에 올리지 않고 조각으로 읽어 제자리에서 가린다
/// ([`mask_file_in_place`]).
pub const SCRUB_MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// 조각으로도 읽지 않는 크기 — 턴 끝을 오래 붙잡지 않는다.
pub const SCRUB_MAX_STREAM_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const CHUNK_BYTES: usize = 4 * 1024 * 1024;
/// Win32 `FILE_FLAG_OPEN_REPARSE_POINT`.
#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

/// JS `encodeURIComponent` — 남기는 글자: `A-Z a-z 0-9 - _ . ! ~ * ' ( )`. 나머지는 UTF-8 바이트마다 `%XX`(대문자).
fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let keep = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            );
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// JS `JSON.stringify(s).slice(1, -1)` — JSON 문자열 안에 적힌 꼴.
fn json_inner(s: &str) -> String {
    let q = serde_json::to_string(s).unwrap_or_default();
    q.get(1..q.len().saturating_sub(1))
        .unwrap_or_default()
        .to_string()
}

/// 정본 `scrubNeedles` — 한 값에서 찾을 글자 바늘들. 긴 것부터(짧은 바늘이 긴 바늘의 일부를 먼저 지워 긴 것이 남는 일을
/// 막는다).
pub fn scrub_needles(value: &[u8]) -> Vec<String> {
    if value.len() < SCRUB_MIN_BYTES {
        return Vec::new();
    }
    let mut out: BTreeSet<String> = BTreeSet::new();
    let mut add = |s: String| {
        if s.len() >= SCRUB_MIN_BYTES {
            out.insert(s);
        }
    };
    let b64 = STANDARD.encode(value);
    add(b64.trim_end_matches('=').to_string());
    add(b64);
    add(URL_SAFE_NO_PAD.encode(value));
    if let Ok(text) = std::str::from_utf8(value) {
        let trimmed = text.trim();
        let mut forms: Vec<&str> = vec![text, trimmed];
        if trimmed.contains('\n') {
            for line in trimmed.split('\n') {
                let line = line.strip_suffix('\r').unwrap_or(line).trim();
                if line.chars().count() >= LINE_MIN_CHARS {
                    forms.push(line);
                }
            }
        }
        for f in forms {
            add(f.to_string());
            // JSON 을 담은 JSON(도구 출력 속 jsonl·진단 로그)은 겹겹이 이스케이프된다 — 세 겹까지.
            let mut inner = json_inner(f);
            for _ in 0..3 {
                add(inner.clone());
                inner = json_inner(&inner);
            }
            add(encode_uri_component(f));
        }
    }
    let mut v: Vec<String> = out.into_iter().collect();
    v.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    v
}

/// 정본 `scrubText` — 바늘을 전부 가리고 바꾼 횟수를 함께 준다.
pub fn scrub_text(text: &str, needles: &[String]) -> (String, usize) {
    let mut replaced = 0;
    let mut out = text.to_string();
    for n in needles {
        if n.is_empty() || !out.contains(n.as_str()) {
            continue;
        }
        replaced += out.matches(n.as_str()).count();
        out = out.replace(n.as_str(), SCRUB_MASK);
    }
    (out, replaced)
}

/// 바이트 판 [`scrub_text`].
fn scrub_bytes(data: &[u8], needles: &[String]) -> (Vec<u8>, usize) {
    let mut replaced = 0;
    let mut out = data.to_vec();
    for n in needles {
        let n = n.as_bytes();
        if n.is_empty() {
            continue;
        }
        // 러너가 여럿이면 바늘이 수십 개다 — 바이트마다 견주지 않고 memmem 으로 찾는다(대부분은 한 번도 없다).
        let hits: Vec<usize> = memchr::memmem::find_iter(&out, n).collect();
        if hits.is_empty() {
            continue;
        }
        let mut next = Vec::with_capacity(out.len());
        let mut from = 0;
        for at in &hits {
            next.extend_from_slice(&out[from..*at]);
            next.extend_from_slice(SCRUB_MASK.as_bytes());
            from = at + n.len();
        }
        next.extend_from_slice(&out[from..]);
        replaced += hits.len();
        out = next;
    }
    (out, replaced)
}

/// 바늘이 있는 자리를 **같은 길이의** `*` 로 덮고 자리 수를 돌려준다. 겹친 자리는 하나로 센다.
pub fn mask_bytes(data: &mut [u8], needles: &[String]) -> usize {
    let spans = needle_spans(data, needles);
    for (from, to) in &spans {
        data[*from..*to].fill(b'*');
    }
    spans.len()
}

/// 바늘들이 덮는 구간(겹치면 합쳐서, 앞에서부터).
fn needle_spans(data: &[u8], needles: &[String]) -> Vec<(usize, usize)> {
    let mut hits: Vec<(usize, usize)> = needles
        .iter()
        .filter(|n| !n.is_empty())
        .flat_map(|n| memchr::memmem::find_iter(data, n.as_bytes()).map(|at| (at, at + n.len())))
        .collect();
    merge_spans(&mut hits);
    hits
}

/// 겹치는 구간을 합쳐 앞에서부터 놓는다.
fn merge_spans<T: Ord + Copy>(spans: &mut Vec<(T, T)>) {
    spans.sort_unstable();
    spans.dedup_by(|next, last| {
        let joined = next.0 < last.1;
        if joined {
            last.1 = last.1.max(next.1);
        }
        joined
    });
}

/// 파일을 조각으로 읽어 `f(조각의 자리, 조각, until)` 을 부른다. 조각은 `overlap` 만큼 겹치고, `until` 앞에서 시작하는 것은
/// 이 조각 안에 온전히 있다(마지막 조각은 `until` = 끝).
pub(crate) fn visit_chunks(
    path: &Path,
    overlap: usize,
    f: &mut dyn FnMut(u64, &[u8], usize),
) -> io::Result<()> {
    visit_open_chunks(&mut fs::File::open(path)?, overlap, f)
}

/// 이미 연 파일의 [`visit_chunks`] — 지금 자리부터 읽는다.
fn visit_open_chunks(
    file: &mut fs::File,
    overlap: usize,
    f: &mut dyn FnMut(u64, &[u8], usize),
) -> io::Result<()> {
    let mut buf: Vec<u8> = Vec::new();
    let mut base = 0u64;
    loop {
        let want = (CHUNK_BYTES.max(overlap * 2) - buf.len()) as u64;
        let got = Read::by_ref(file).take(want).read_to_end(&mut buf)?;
        let last = (got as u64) < want;
        let until = if last { buf.len() } else { buf.len() - overlap };
        f(base, &buf, until);
        if last {
            return Ok(());
        }
        buf.drain(..until);
        base += until as u64;
    }
}

/// 파일을 제자리에서 같은 길이로 가린다 — 크기와 다른 바이트의 자리가 그대로라 다른 프로세스가 끝에 덧쓰는 중이어도 줄을 잃지
/// 않고, 큰 파일도 조각만 메모리에 올린다. 없거나 일반 파일이 아니면(심링크 포함) 0. 한 번 연 핸들로 끝까지 읽고 쓴다.
pub fn mask_file_in_place(path: &Path, needles: &[String]) -> io::Result<usize> {
    let Some(longest) = needles.iter().map(String::len).max().filter(|n| *n > 0) else {
        return Ok(0);
    };
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_file() => {}
        _ => return Ok(0),
    }
    // 쓰기로 못 여는 파일도 읽어는 본다 — 가릴 것이 있을 때만 실패다.
    let (mut file, denied) = match open_in_place(path, true) {
        Ok(f) => (f, None),
        Err(e) => (open_in_place(path, false)?, Some(e)),
    };
    let mut spans: Vec<(u64, u64)> = Vec::new();
    visit_open_chunks(&mut file, longest, &mut |base, data, _| {
        spans.extend(
            needle_spans(data, needles)
                .into_iter()
                .map(|(from, to)| (base + from as u64, base + to as u64)),
        );
    })?;
    // 조각이 겹친 몫은 두 번 본다 — 뒤 조각에서 더 앞에서 시작하는 구간이 나올 수 있어 다 모은 뒤 합친다.
    merge_spans(&mut spans);
    if spans.is_empty() {
        return Ok(0);
    }
    if let Some(e) = denied {
        return Err(e);
    }
    for (from, to) in &spans {
        file.seek(SeekFrom::Start(*from))?;
        file.write_all(&vec![b'*'; usize::try_from(to - from).unwrap_or(0)])?;
    }
    file.sync_all()?;
    Ok(spans.len())
}

/// 링크를 따라가지 않고 연 뒤, **연 핸들**이 일반 파일인지 본다.
pub(crate) fn open_in_place(path: &Path, write: bool) -> io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(write);
    #[cfg(unix)]
    opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    // 링크(reparse point) 자신을 연다 — 아래에서 일반 파일이 아니라고 거절된다.
    #[cfg(windows)]
    opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    let file = opts.open(path)?;
    if !file.metadata()?.file_type().is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    Ok(file)
}

/// 파일에 바늘이 하나라도 있는가.
pub(crate) fn contains_any(path: &Path, needles: &[String]) -> io::Result<bool> {
    let overlap = needles.iter().map(String::len).max().unwrap_or(0);
    let mut hit = false;
    visit_chunks(path, overlap, &mut |_, data, _| {
        hit = hit
            || needles
                .iter()
                .any(|n| !n.is_empty() && memchr::memmem::find(data, n.as_bytes()).is_some());
    })?;
    Ok(hit)
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn tmp_name(dir: &Path) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(
        ".{:x}{:x}{:x}.scrub",
        std::process::id(),
        nanos,
        seq
    ))
}

/// 정본 `scrubFile` — 파일 하나를 가린다. 없거나 일반 파일이 아니면(심링크 포함) 0. 바이트로 찾아 바꾼다 — UTF-8 이
/// 아닌 조각이 섞인 기록도 건너뛰지 않고, 바늘 밖 바이트는 그대로 둔다(정본은 손실 변환해 다시 쓴다).
pub fn scrub_file(path: &Path, needles: &[String]) -> io::Result<usize> {
    if needles.is_empty() {
        return Ok(0);
    }
    let Ok(info) = fs::symlink_metadata(path) else {
        return Ok(0);
    };
    if !info.file_type().is_file() {
        return Ok(0);
    }
    let before = fs::read(path)?;
    let (text, replaced) = scrub_bytes(&before, needles);
    if replaced == 0 {
        return Ok(0);
    }
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = tmp_name(dir);
    #[cfg(unix)]
    let write = || -> io::Result<()> {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        opts.mode(info.permissions().mode() & 0o777);
        let mut f = opts.open(&tmp)?;
        f.write_all(&text)?;
        f.sync_all()?;
        // umask 가 mode 를 깎았을 수 있다 — 원래 mode 로 맞춘다.
        fs::set_permissions(
            &tmp,
            fs::Permissions::from_mode(info.permissions().mode() & 0o777),
        )?;
        fs::rename(&tmp, path)
    };
    #[cfg(windows)]
    let write = || -> io::Result<()> {
        // 임시 파일은 나·SYSTEM 만 여는 DACL 로, 링크를 따라가지 않고 새로 만든다(폴더 상속 DACL 보다 좁다).
        let mut f = harkroom_os::privfs::create_new_private_nofollow(&tmp)?;
        f.write_all(&text)?;
        f.sync_all()?;
        drop(f);
        // Windows rename 은 읽기 전용 대상을 덮지 못한다 — 원본의 표시를 잠깐 풀고, 덮은 뒤 새 파일에 다시 건다.
        let readonly = info.permissions().readonly();
        if readonly {
            let mut p = info.permissions();
            p.set_readonly(false);
            fs::set_permissions(path, p)?;
        }
        if let Err(e) = fs::rename(&tmp, path) {
            if readonly {
                let _ = fs::set_permissions(path, info.permissions());
            }
            return Err(e);
        }
        if readonly {
            let mut p = fs::metadata(path)?.permissions();
            p.set_readonly(true);
            fs::set_permissions(path, p)?;
        }
        Ok(())
    };
    if let Err(e) = write() {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(replaced)
}

/// 가리기 결과 — 바꾼 곳 수와, 오류로 가리지 못한 파일 수.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrubTally {
    pub replaced: usize,
    pub failed: usize,
}

impl std::ops::AddAssign for ScrubTally {
    fn add_assign(&mut self, o: Self) {
        self.replaced += o.replaced;
        self.failed += o.failed;
    }
}

/// 정본 `scrubPath` — 파일이면 가리고, 디렉터리면 그 아래 **일반 파일**을 전부 가린다(security T1). 심링크는 따라가지
/// 않고, 깊이와 파일 크기에 상한을 둔다. 크기로 건너뛴 파일은 `on_skip` 에 경로만 알린다(값은 아니다).
///
/// **파일 하나가 실패해도 멈추지 않는다**(#2010 security 낮음): 권한·잠금·디스크 오류는 `on_error` 에 그 경로를 알리고
/// 다음 파일로 간다 — 가운데서 멈추면 뒤 파일에 열쇠가 남는다(가리기가 열린 쪽으로 실패). 합계와 실패 수를 돌려준다.
pub fn scrub_path(
    path: &Path,
    needles: &[String],
    on_skip: &mut dyn FnMut(&Path),
    on_error: &mut dyn FnMut(&Path, &io::Error),
) -> ScrubTally {
    let mut tally = ScrubTally::default();
    scrub_path_at(path, needles, on_skip, on_error, 0, &mut tally);
    tally
}

fn scrub_path_at(
    path: &Path,
    needles: &[String],
    on_skip: &mut dyn FnMut(&Path),
    on_error: &mut dyn FnMut(&Path, &io::Error),
    depth: usize,
    tally: &mut ScrubTally,
) {
    if needles.is_empty() {
        return;
    }
    let Ok(info) = fs::symlink_metadata(path) else {
        return;
    };
    let ft = info.file_type();
    if ft.is_file() {
        if info.len() > SCRUB_MAX_STREAM_BYTES {
            on_skip(path);
            return;
        }
        let res = if info.len() > SCRUB_MAX_FILE_BYTES {
            mask_file_in_place(path, needles)
        } else {
            scrub_file(path, needles)
        };
        match res {
            Ok(n) => tally.replaced += n,
            Err(e) => {
                tally.failed += 1;
                on_error(path, &e);
            }
        }
        return;
    }
    if !ft.is_dir() || depth >= SCRUB_MAX_DEPTH {
        return;
    }
    let rd = match fs::read_dir(path) {
        Ok(rd) => rd,
        Err(e) => {
            // 디렉터리를 못 열면 그 아래는 하나도 못 가렸다 — 조용히 넘기지 않는다.
            tally.failed += 1;
            on_error(path, &e);
            return;
        }
    };
    let mut names: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    names.sort();
    for p in names {
        scrub_path_at(&p, needles, on_skip, on_error, depth + 1, tally);
    }
}

/// 가리기([`scrub_path`])가 다시 쓸 수 있는 파일마다 `f` 를 부른다 — 심링크는 따라가지 않고, 깊이·크기 상한도 같다.
pub fn visit_record_files(path: &Path, f: &mut dyn FnMut(&Path)) {
    visit_at(path, f, 0);
}

fn visit_at(path: &Path, f: &mut dyn FnMut(&Path), depth: usize) {
    let Ok(info) = fs::symlink_metadata(path) else {
        return;
    };
    if info.file_type().is_file() {
        if info.len() <= SCRUB_MAX_STREAM_BYTES {
            f(path);
        }
    } else if info.file_type().is_dir()
        && depth < SCRUB_MAX_DEPTH
        && let Ok(rd) = fs::read_dir(path)
    {
        for e in rd.flatten() {
            visit_at(&e.path(), f, depth + 1);
        }
    }
}

/// 여러 값의 바늘을 합친다(긴 것부터).
pub fn needles_of<'a>(values: impl IntoIterator<Item = &'a [u8]>) -> Vec<String> {
    merge_needles(values.into_iter().map(scrub_needles))
}

/// 바늘 목록들을 겹침 없이 합친다(긴 것부터).
pub fn merge_needles(lists: impl IntoIterator<Item = Vec<String>>) -> Vec<String> {
    let all: BTreeSet<String> = lists.into_iter().flatten().collect();
    let mut v: Vec<String> = all.into_iter().collect();
    v.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    v
}

/// 정본 `turnKeyNeedles` — 턴 열쇠 값들의 바늘.
pub fn turn_key_needles(values: &[&str]) -> Vec<String> {
    needles_of(values.iter().map(|v| v.as_bytes()))
}

/// 정본 `scrubTurnKeys` — 턴이 끝난 뒤 기록 경로마다 턴 열쇠를 가린다. 실패는 턴을 실패로 만들지 않는다(로그만).
/// 로그에는 경로·횟수·오류 종류만 남기고 값은 찍지 않는다. 합계와 실패 수를 돌려준다.
pub fn scrub_turn_keys(key: &str, paths: &[PathBuf], needles: &[String]) -> ScrubTally {
    let mut total = ScrubTally::default();
    if needles.is_empty() {
        return total;
    }
    for path in paths {
        let mut skip = |p: &Path| {
            eprintln!(
                "[mentionTurn] {key}: {}: 너무 커서 턴 열쇠를 가리지 못했다",
                p.display()
            );
        };
        let mut err = |p: &Path, e: &io::Error| {
            eprintln!(
                "[mentionTurn] {key}: 턴 열쇠 가리기 실패({}) — {:?}",
                p.display(),
                e.kind()
            );
        };
        let t = scrub_path(path, needles, &mut skip, &mut err);
        if t.replaced > 0 {
            eprintln!(
                "[mentionTurn] {key}: {}: 턴 열쇠 {}곳을 가렸다",
                path.display(),
                t.replaced
            );
        }
        if t.failed > 0 {
            eprintln!(
                "[mentionTurn] {key}: {}: 실패 {}곳 — 나머지는 계속 가렸다",
                path.display(),
                t.failed
            );
        }
        total += t;
    }
    total
}

#[cfg(test)]
#[path = "secret_scrub_tests.rs"]
mod tests;
