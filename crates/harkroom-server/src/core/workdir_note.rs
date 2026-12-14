//! N2 — 작업 폴더 지문의 서버 쪽. 러너가 턴 시작과 끝에 뜬 지문이 **달라졌는가 한 칸**(`workdirChanged`)을 임대 끝내기
//! (`POST /agent/turn-leases/{id}/end`) 본문에 싣는다. 경로·파일 이름·지문·내용은 오지 않는다.
//!
//! - 자리: 끝내기가 성공하면 그 칸을 임대 id 로 잠깐 적어 두고([`put`]), 같은 프로세스에서 3초 뒤 도는 턴 끝 판정과 목적 루프가
//!   읽는다([`get`]). 판정이 끝나면 지운다([`take`]). 늦은 판정(끝내기 없이 만료된 임대)에는 칸이 없다 — 「모름」이다.
//! - 쓰임: 목적 루프의 진전 판정. 스위치 [`SWITCH_ENV`] 가 `on` 이면 「지문은 그대로인데 작업 폴더가 달라진 회차」를 진전으로
//!   친다([`super::objective_loop::with_workdir`]) — 터미널 안에서만 한 일(커밋·파일 고침)이 헛돎으로 읽히지 않는다. 켜져 있을
//!   때만 임대 발급 답에 [`LEASE_FIELD`] 를 실어 러너가 지문을 뜨게 한다 — 꺼져 있으면 러너는 작업 폴더를 건드리지 않고, 다시
//!   부름 사건(`loop.recalled`)과 턴 끝 측정(`turn.judged`)의 그 칸은 비어 있다.
//! - 이 값은 러너가 스스로 올리는 것이다. **간격을 고르는 데만** 쓴다 — 닫기·권한 판정에는 닿지 않는다. 거짓으로 `true` 를 올려도
//!   얻는 것은 「다시 부르는 간격이 2분으로 돌아간다」뿐이다.
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// 스위치 환경 변수 — `on` 일 때만 작업 폴더 변화를 진전으로 친다. `mark` 는 지문만 뜬다(기록만). 기본 꺼짐.
pub const SWITCH_ENV: &str = super::switches::WORKDIR_PROGRESS.key;
/// 임대 발급 답의 칸 이름 — 스위치가 `mark`·`on` 일 때만 `true` 로 싣는다. 러너는 이 칸이 참일 때만 지문을 뜬다.
pub const LEASE_FIELD: &str = "workdirMark";
/// 끝내기 본문의 칸 이름.
pub const BODY_FIELD: &str = "workdirChanged";
/// 적어 두는 칸 수 상한 — 차면 오래된 것부터 걷고, 그래도 차 있으면 새 칸을 버린다(「모름」으로 돈다).
pub const MAX_NOTES: usize = 4096;
/// 이보다 오래된 칸은 판정이 읽지 않은 것이다(판정은 끝내기 3초 뒤에 돈다).
pub const NOTE_TTL: Duration = Duration::from_secs(10 * 60);

/// 본문에서 칸을 읽는다 — 참·거짓 글자 그대로일 때만. 그 밖(없음·숫자·글자)은 「모름」.
pub fn parse(body: &Value) -> Option<bool> {
    body.as_object()?.get(BODY_FIELD)?.as_bool()
}

/// 스위치 글자를 읽는다 — `on` 만 켬. 앞뒤 공백·대소문자는 가리지 않는다.
pub fn parse_switch(raw: Option<&str>) -> bool {
    raw.is_some_and(|v| v.trim().eq_ignore_ascii_case("on"))
}

/// 지문을 뜨게 하는 글자인가 — `mark`·`on`. 앞뒤 공백·대소문자는 가리지 않는다.
pub fn parse_mark(raw: Option<&str>) -> bool {
    raw.is_some_and(|v| {
        let v = v.trim();
        v.eq_ignore_ascii_case("mark") || v.eq_ignore_ascii_case("on")
    })
}

/// 진전에 치는가(`on`) — 값은 스위치 등록부가 읽는다(`switches::read`: 스위치 표 → env).
pub fn on() -> bool {
    parse_switch(Some(super::switches::read(
        &super::switches::WORKDIR_PROGRESS,
    )))
}

/// 러너에게 지문을 뜨게 하는가(`mark`·`on`). `mark` 는 사건·측정의 칸만 채우고 진전에는 치지 않는다([`on`]).
pub fn marks() -> bool {
    parse_mark(Some(super::switches::read(
        &super::switches::WORKDIR_PROGRESS,
    )))
}

/// 그 에이전트에게 유효한 [`on`] 과 출처(시험 범위 값인가) — `agent` 는 서버가 아는 주체(임대의 에이전트)다.
pub fn on_for(agent: &str) -> (bool, bool) {
    let r = super::switches::read_traced(&super::switches::WORKDIR_PROGRESS, Some(agent));
    (parse_switch(Some(r.value)), r.trial)
}

/// 그 에이전트에게 유효한 [`marks`] — `agent` 는 서버가 아는 주체(임대를 받는 에이전트)다.
pub fn marks_for(agent: &str) -> bool {
    parse_mark(Some(super::switches::read_for(
        &super::switches::WORKDIR_PROGRESS,
        Some(agent),
    )))
}

fn notes() -> std::sync::MutexGuard<'static, HashMap<String, (bool, Instant)>> {
    static NOTES: OnceLock<Mutex<HashMap<String, (bool, Instant)>>> = OnceLock::new();
    NOTES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// 끝난 임대의 칸을 적는다.
pub fn put(lease_id: &str, changed: bool) {
    let mut m = notes();
    if m.len() >= MAX_NOTES {
        let now = Instant::now();
        m.retain(|_, (_, at)| now.duration_since(*at) < NOTE_TTL);
        if m.len() >= MAX_NOTES {
            return;
        }
    }
    m.insert(lease_id.to_owned(), (changed, Instant::now()));
}

/// 그 임대의 칸(지우지 않는다).
pub fn get(lease_id: &str) -> Option<bool> {
    notes().get(lease_id).map(|(c, _)| *c)
}

/// 그 임대의 칸을 읽고 지운다 — 판정이 끝날 때 부른다.
pub fn take(lease_id: &str) -> Option<bool> {
    notes().remove(lease_id).map(|(c, _)| c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn body_field_is_read_only_as_a_plain_bool() {
        assert_eq!(
            parse(&json!({ "token": "t", "workdirChanged": true })),
            Some(true)
        );
        assert_eq!(
            parse(&json!({ "token": "t", "workdirChanged": false })),
            Some(false)
        );
        for odd in [
            json!({ "token": "t" }),
            json!({ "workdirChanged": "true" }),
            json!({ "workdirChanged": 1 }),
            json!({ "workdirChanged": null }),
            json!([true]),
        ] {
            assert_eq!(parse(&odd), None, "{odd}");
        }
    }

    #[test]
    fn switch_is_on_only_for_on() {
        assert!(parse_switch(Some("on")));
        assert!(parse_switch(Some(" ON ")));
        for off in [
            None,
            Some(""),
            Some("off"),
            Some("shadow"),
            Some("1"),
            Some("true"),
        ] {
            assert!(!parse_switch(off), "{off:?}");
        }
        assert_eq!(SWITCH_ENV, "HARKROOM_WORKDIR_PROGRESS");
    }

    #[test]
    fn notes_are_read_per_lease_and_taken_once() {
        put("n2-lease-a", true);
        put("n2-lease-b", false);
        assert_eq!(get("n2-lease-a"), Some(true));
        assert_eq!(get("n2-lease-a"), Some(true), "읽기는 지우지 않는다");
        assert_eq!(take("n2-lease-a"), Some(true));
        assert_eq!(take("n2-lease-a"), None);
        assert_eq!(get("n2-lease-b"), Some(false));
        assert_eq!(take("n2-lease-b"), Some(false));
        assert_eq!(get("n2-lease-none"), None);
    }
}
