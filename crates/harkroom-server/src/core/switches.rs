//! SW1 — 스위치 등록부와 읽기 함수 하나.
//!
//! 「시험 요청으로 재고 저절로 켬」 장치(안 A: 실행 중 스위치 표 + 서버 판정기)의 첫 조각이다. 이 판은 **값의 출처가 env 하나**다 —
//! 동작은 옮기기 전과 같다. 뒤 판이 스위치 표의 값을 env 앞에 세울 때 고칠 곳은 [`read`] 하나다.
//!
//! - 등록부([`REGISTRY`]): 이 길로 읽는 스위치의 키·받는 값·기본값·등급. 등록부에 없는 키는 이 길로 읽지 못한다([`find`]).
//! - 읽기([`read`]): 지금 유효한 값 — 받는 값 가운데 하나를 돌려준다. 없거나 모르는 글자는 기본값이다([`resolve`]).
//!   env 는 프로세스에서 한 번만 읽는다(파드가 뜬 뒤 바뀌지 않는다, `env_once` 와 같은 약속).
//! - 등급([`Grade`]): 시험을 통과했을 때 사람 카드 없이 켜도 되는가. 이 판에서는 아무도 읽지 않는다 — 켜는 장치가 아직 없다.
//!   등급을 코드에 두는 까닭은 PR 에서 검토받기 위해서다.
//!
//! 값의 뜻(무엇이 켬인가)은 스위치를 쓰는 모듈의 판정 함수가 그대로 가진다(`parse_wait_switch`·`parse_scope`·
//! `workdir_note::parse_switch`). 여기는 「어느 글자가 지금 값인가」만 답한다.
use std::sync::OnceLock;

/// 시험을 통과했을 때 켜는 길.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grade {
    /// 사람 카드 없이 켜도 된다 — 끄면 그대로 원복되고, 권한·비밀·머지·비용 상한을 넓히지 않고, 지우는 데이터가 없다.
    Auto,
    /// 시험을 통과해도 사람 카드가 필요하다.
    Card,
}

/// 등록부 한 줄.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Switch {
    /// 환경 변수 이름이자 스위치의 키.
    pub key: &'static str,
    /// 받는 값(소문자). 이 밖의 글자는 기본값으로 읽는다.
    pub values: &'static [&'static str],
    /// 기본값 — `values` 가운데 하나이고, 옛 동작 그대로인 값이다.
    pub default: &'static str,
    pub grade: Grade,
}

/// V1 — `on` 이면 근거 없는 `waiting` 선언을 거절하고 목적 루프가 그런 선언만으로는 쉬지 않는다.
pub const WAIT_BASIS: Switch = Switch {
    key: "HARKROOM_WAIT_BASIS",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// N1 — 목적 루프가 진전을 가리는 지문의 범위. `work` 면 일 단위 지문이다.
pub const PROGRESS_SCOPE: Switch = Switch {
    key: "HARKROOM_PROGRESS_SCOPE",
    values: &["thread", "work"],
    default: "thread",
    grade: Grade::Auto,
};

/// N2 — `on` 이면 턴 동안 작업 폴더가 달라진 것을 진전으로 친다.
pub const WORKDIR_PROGRESS: Switch = Switch {
    key: "HARKROOM_WORKDIR_PROGRESS",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// V3 — `on` 이면 위임 담당의 「진행 소식」(결과 글이 아닌 턴 끝 update)으로는 위임자를 깨우지 않는다. 결말·막힘·물음은 그대로 깨운다.
pub const NO_PROGRESS_WAKE: Switch = Switch {
    key: "HARKROOM_NO_PROGRESS_WAKE",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// 이 길로 읽는 스위치 전부. 줄을 더할 때는 여기에도 넣는다 — 빠진 줄은 [`read`] 가 env 없이 기본값으로 답한다.
pub const REGISTRY: &[Switch] = &[
    WAIT_BASIS,
    PROGRESS_SCOPE,
    WORKDIR_PROGRESS,
    NO_PROGRESS_WAKE,
];

/// 키로 등록부 줄을 찾는다.
pub fn find(key: &str) -> Option<&'static Switch> {
    REGISTRY.iter().find(|s| s.key == key)
}

/// 글자 → 그 스위치의 값(순수). 앞뒤 공백·대소문자는 가리지 않는다. 없거나 받는 값이 아니면 기본값이다.
pub fn resolve(sw: &Switch, raw: Option<&str>) -> &'static str {
    let Some(raw) = raw else { return sw.default };
    let raw = raw.trim();
    sw.values
        .iter()
        .copied()
        .find(|v| v.eq_ignore_ascii_case(raw))
        .unwrap_or(sw.default)
}

/// 등록부 차례대로 env 에서 읽은 값(프로세스에 한 번).
fn from_env() -> &'static [&'static str] {
    static VALUES: OnceLock<Vec<&'static str>> = OnceLock::new();
    VALUES.get_or_init(|| {
        REGISTRY
            .iter()
            .map(|s| resolve(s, std::env::var(s.key).ok().as_deref()))
            .collect()
    })
}

/// 지금 유효한 값. 이 판은 env 만 본다. 등록부에 없는 줄은 기본값이다.
pub fn read(sw: &Switch) -> &'static str {
    REGISTRY
        .iter()
        .position(|s| s.key == sw.key)
        .map_or(sw.default, |i| from_env()[i])
}

/// 기동 때 한 번 읽어 둔다(`routes::router`).
pub fn force_all() {
    from_env();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_rows_are_well_formed() {
        for (i, s) in REGISTRY.iter().enumerate() {
            assert!(s.key.starts_with("HARKROOM_"), "{}", s.key);
            assert!(s.values.contains(&s.default), "{} default", s.key);
            for v in s.values {
                assert_eq!(*v, v.trim().to_ascii_lowercase(), "{} value {v}", s.key);
            }
            assert!(
                REGISTRY[..i].iter().all(|p| p.key != s.key),
                "{} twice",
                s.key
            );
        }
    }

    #[test]
    fn the_three_moved_switches_keep_their_names_and_defaults() {
        assert_eq!(WAIT_BASIS.key, "HARKROOM_WAIT_BASIS");
        assert_eq!(WAIT_BASIS.default, "off");
        assert_eq!(PROGRESS_SCOPE.key, "HARKROOM_PROGRESS_SCOPE");
        assert_eq!(PROGRESS_SCOPE.default, "thread");
        assert_eq!(WORKDIR_PROGRESS.key, "HARKROOM_WORKDIR_PROGRESS");
        assert_eq!(WORKDIR_PROGRESS.default, "off");
        assert_eq!(REGISTRY.len(), 4);
    }

    #[test]
    fn the_progress_wake_switch_is_off_by_default() {
        assert_eq!(NO_PROGRESS_WAKE.key, "HARKROOM_NO_PROGRESS_WAKE");
        assert_eq!(NO_PROGRESS_WAKE.default, "off");
        assert_eq!(resolve(&NO_PROGRESS_WAKE, Some("1")), "off");
        assert_eq!(resolve(&NO_PROGRESS_WAKE, Some("true")), "off");
        assert_eq!(resolve(&NO_PROGRESS_WAKE, Some(" On ")), "on");
        assert_eq!(find("HARKROOM_NO_PROGRESS_WAKE"), Some(&NO_PROGRESS_WAKE));
    }

    #[test]
    fn resolve_takes_only_known_values() {
        assert_eq!(resolve(&WAIT_BASIS, None), "off");
        assert_eq!(resolve(&WAIT_BASIS, Some("")), "off");
        assert_eq!(resolve(&WAIT_BASIS, Some("on")), "on");
        assert_eq!(resolve(&WAIT_BASIS, Some(" ON\n")), "on");
        assert_eq!(resolve(&WAIT_BASIS, Some("shadow")), "off");
        assert_eq!(resolve(&WAIT_BASIS, Some("1")), "off");
        assert_eq!(resolve(&WAIT_BASIS, Some("true")), "off");
        assert_eq!(resolve(&PROGRESS_SCOPE, Some("Work ")), "work");
        assert_eq!(resolve(&PROGRESS_SCOPE, Some("on")), "thread");
        assert_eq!(resolve(&PROGRESS_SCOPE, None), "thread");
    }

    /// 옮기기 전과 같은 답 — 어떤 글자를 넣어도 「등록부로 고른 값 → 옛 판정 함수」가 「옛 판정 함수에 바로」와 같다.
    #[test]
    fn the_registry_path_answers_like_the_old_parsers() {
        use crate::core::mcp::objective::parse_wait_switch;
        use crate::core::objective_loop::parse_scope;
        use crate::core::workdir_note::parse_switch;
        let raws = [
            None,
            Some(""),
            Some("on"),
            Some("ON"),
            Some(" on "),
            Some("off"),
            Some("shadow"),
            Some("work"),
            Some(" WORK\t"),
            Some("thread"),
            Some("1"),
            Some("true"),
            Some("o n"),
            Some("on,work"),
        ];
        for raw in raws {
            assert_eq!(
                parse_wait_switch(Some(resolve(&WAIT_BASIS, raw))),
                parse_wait_switch(raw),
                "{raw:?}"
            );
            assert_eq!(
                parse_scope(Some(resolve(&PROGRESS_SCOPE, raw))),
                parse_scope(raw),
                "{raw:?}"
            );
            assert_eq!(
                parse_switch(Some(resolve(&WORKDIR_PROGRESS, raw))),
                parse_switch(raw),
                "{raw:?}"
            );
        }
    }

    #[test]
    fn find_knows_only_registered_keys() {
        assert_eq!(find("HARKROOM_WAIT_BASIS"), Some(&WAIT_BASIS));
        assert_eq!(find("HARKROOM_OBJECTIVE_LOOP"), None);
        assert_eq!(find("harkroom_wait_basis"), None);
    }

    /// 등록부에 없는 줄은 env 를 읽지 않고 기본값이다.
    #[test]
    fn an_unregistered_row_reads_its_default() {
        let stray = Switch {
            key: "HARKROOM_NOT_IN_REGISTRY",
            values: &["off", "on"],
            default: "off",
            grade: Grade::Card,
        };
        assert_eq!(read(&stray), "off");
    }
}
