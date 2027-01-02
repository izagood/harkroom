//! 지금 안 쓰는 하네스(opencode·kilo·pi·omp)와 아직 공개하지 않은 하네스(grok) 묶음과 그것을 여는 플래그 하나.
//!
//! 기본은 꺼짐이다. 어댑터·등록부·시험은 그대로 있고, 꺼져 있으면 오퍼레이터는 목록·능력·계정 풀에서 빼고 러너는 그 하네스의
//! 턴을 띄우지 않는다(다른 하네스로 바꿔 돌리지 않는다). 다시 쓰려면 플래그만 켠다. 서버도 같은 이름의 env 를 읽는다.

/// 플래그 이름 — `on` 일 때만 켜짐이다.
pub const EXTRA_HARNESSES_ENV: &str = "HARKROOM_EXTRA_HARNESSES";

/// 플래그 뒤에 있는 하네스 — 러너·서버 하네스 이름이다.
pub const EXTRA_HARNESSES: [&str; 5] = ["opencode", "kilo", "pi", "omp", "grok"];

/// 플래그 값의 뜻. `on` 만 켜짐이고 없음·그 밖의 값은 꺼짐이다.
pub fn extra_harnesses_enabled(raw: Option<&str>) -> bool {
    raw.map(str::trim) == Some("on")
}

/// 이 하네스를 쓸 수 있는가. 플래그 밖의 이름은 여기서 막지 않는다.
pub fn harness_open(harness: &str, extra_on: bool) -> bool {
    extra_on || !EXTRA_HARNESSES.contains(&harness)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_on_opens_the_extras() {
        for v in [
            None,
            Some(""),
            Some("off"),
            Some("1"),
            Some("true"),
            Some("ON"),
        ] {
            assert!(!extra_harnesses_enabled(v), "{v:?}");
        }
        assert!(extra_harnesses_enabled(Some("on")));
        assert!(extra_harnesses_enabled(Some(" on ")));
        for h in EXTRA_HARNESSES {
            assert!(!harness_open(h, false), "{h}");
            assert!(harness_open(h, true), "{h}");
        }
        for h in ["claude-code", "codex"] {
            assert!(harness_open(h, false) && harness_open(h, true), "{h}");
        }
    }

    #[test]
    fn registry_rows_are_either_base_or_extra() {
        let base: Vec<&str> = crate::HARNESS_REGISTRY
            .iter()
            .map(|r| r.runner_id)
            .filter(|h| harness_open(h, false))
            .collect();
        assert_eq!(base, ["claude-code", "codex"]);
        for h in EXTRA_HARNESSES {
            assert!(crate::HARNESS_REGISTRY.iter().any(|r| r.runner_id == h));
        }
    }
}
