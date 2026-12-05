//! 켜는 값(스위치)을 env 와 `operator.json` 에서 읽는다(EE2).
//!
//! 깨움 넘기기(`HARKROOM_WAKE_TURN`)·좁히지 않은 잡기(`HARKROOM_WORK_PULL`)는 env 로만 켤 수 있었다. 오퍼레이터는 앱과 따로 사는
//! 프로세스라 env 는 **띄운 쪽이 그때 갖고 있던 값**이다 — 앱이 판올림 뒤 스스로 다시 뜨면 로그인 세션의 값을 못 물려받아
//! 스위치가 조용히 꺼졌다. 그래서 이 커뮤니티의 `operator.json`(판올림·재시작에도 남는다)에서도 읽는다.
//!
//! - **env 가 있으면 env 가 이긴다**(빈 값은 없는 것으로 친다). env 값의 뜻은 전과 같다 — 켜는 낱말이 아니면 꺼짐이다.
//! - env 가 없으면 `operator.json` 최상위의 `wakeTurn`·`workPull` 이 **`true` 일 때만** 켠다(`commandHook` 과 같은 꼴).
//!   못 읽은 파일·다른 꼴의 값은 꺼짐이다.
//! - 오퍼레이터가 **뜰 때 한 번** 읽는다. 러너에는 띄울 때마다 그 값을 명시해 넘긴다(`assignments.rs` `runner_env`) —
//!   오퍼레이터와 그 러너들이 늘 같은 값으로 돈다. 파일을 고친 뒤에는 오퍼레이터를 다시 띄워야 한다(판올림 때는 저절로 다시 뜬다).

use serde_json::{Map, Value};

/// `operator.json` 의 깨움 넘기기 칸.
pub const WAKE_TURN_KEY: &str = "wakeTurn";
/// `operator.json` 의 좁히지 않은 잡기 칸.
pub const WORK_PULL_KEY: &str = "workPull";

/// 값이 어디서 왔는가(기동 로그에 적는다).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Env,
    Config,
    /// 어디에도 없다 — 기본(꺼짐).
    Default,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Switch {
    pub on: bool,
    pub source: Source,
}

/// 기동 때 읽은 한 벌.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Switches {
    pub wake_turn: Switch,
    pub work_pull: Switch,
}

/// 스위치 하나. `parse` 는 env 값의 뜻(스위치마다 켜는 낱말이 다르다).
pub fn resolve(
    env: Option<&str>,
    config: Option<&Map<String, Value>>,
    key: &str,
    parse: fn(Option<&str>) -> bool,
) -> Switch {
    if let Some(v) = env.filter(|v| !v.trim().is_empty()) {
        return Switch {
            on: parse(Some(v)),
            source: Source::Env,
        };
    }
    match config.and_then(|c| c.get(key)) {
        Some(v) => Switch {
            on: v == &Value::Bool(true),
            source: Source::Config,
        },
        None => Switch {
            on: false,
            source: Source::Default,
        },
    }
}

impl Switches {
    /// `env` 는 이름으로 env 값을 준다. `config` 는 읽은 `operator.json`(못 읽었으면 `None`).
    pub fn read(env: impl Fn(&str) -> Option<String>, config: Option<&Map<String, Value>>) -> Self {
        Self {
            wake_turn: resolve(
                env(crate::wake_forward::WAKE_TURN_ENV).as_deref(),
                config,
                WAKE_TURN_KEY,
                crate::wake_forward::enabled,
            ),
            work_pull: resolve(
                env(crate::work_claims::WORK_PULL_ENV).as_deref(),
                config,
                WORK_PULL_KEY,
                crate::work_claims::pull_enabled,
            ),
        }
    }

    /// 기동 로그 한 줄 — 켜졌는지와 어디서 읽었는지(값 자체는 적지 않는다).
    pub fn log_line(&self) -> String {
        let one = |s: Switch| {
            format!(
                "{}({})",
                if s.on { "켬" } else { "끔" },
                match s.source {
                    Source::Env => "env",
                    Source::Config => "operator.json",
                    Source::Default => "기본",
                }
            )
        };
        format!(
            "스위치: 깨움 넘기기 {} · 좁히지 않은 잡기 {}",
            one(self.wake_turn),
            one(self.work_pull)
        )
    }
}

/// 러너에 넘기는 `HARKROOM_WAKE_TURN` 값 — 늘 명시한다(러너는 `on` 만 켜짐으로 읽는다).
pub fn wake_turn_env_value(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cfg(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn read(env: &[(&str, &str)], config: Option<&Map<String, Value>>) -> Switches {
        Switches::read(
            |k| {
                env.iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| (*v).to_string())
            },
            config,
        )
    }

    #[test]
    fn nothing_anywhere_is_off() {
        let s = read(&[], None);
        assert_eq!(
            (s.wake_turn.on, s.wake_turn.source),
            (false, Source::Default)
        );
        assert_eq!(
            (s.work_pull.on, s.work_pull.source),
            (false, Source::Default)
        );
        let empty = cfg(json!({"communities": {}}));
        assert_eq!(read(&[], Some(&empty)), s);
    }

    #[test]
    fn config_turns_on_when_env_is_absent() {
        let c = cfg(json!({"wakeTurn": true, "workPull": true}));
        let s = read(&[], Some(&c));
        assert_eq!((s.wake_turn.on, s.wake_turn.source), (true, Source::Config));
        assert_eq!((s.work_pull.on, s.work_pull.source), (true, Source::Config));
        // 한 칸만 켜면 그 칸만.
        let s = read(&[], Some(&cfg(json!({"wakeTurn": true}))));
        assert!(s.wake_turn.on);
        assert!(!s.work_pull.on);
    }

    #[test]
    fn only_json_true_turns_config_on() {
        for v in [
            json!("on"),
            json!("true"),
            json!(1),
            json!(false),
            json!(null),
            json!({}),
        ] {
            let c = cfg(json!({"wakeTurn": v, "workPull": v}));
            let s = read(&[], Some(&c));
            assert!(!s.wake_turn.on, "{v}");
            assert!(!s.work_pull.on, "{v}");
            assert_eq!(s.wake_turn.source, Source::Config);
        }
    }

    #[test]
    fn env_wins_over_config_both_ways() {
        let on = cfg(json!({"wakeTurn": true, "workPull": true}));
        // env 가 끄면 설정이 켜도 꺼진다.
        let s = read(
            &[("HARKROOM_WAKE_TURN", "off"), ("HARKROOM_WORK_PULL", "0")],
            Some(&on),
        );
        assert_eq!((s.wake_turn.on, s.wake_turn.source), (false, Source::Env));
        assert_eq!((s.work_pull.on, s.work_pull.source), (false, Source::Env));
        // env 가 켜면 설정이 꺼도 켜진다 — 낱말의 뜻은 전과 같다(깨움은 `on` 만, 잡기는 on·1·true).
        let off = cfg(json!({"wakeTurn": false, "workPull": false}));
        let s = read(
            &[("HARKROOM_WAKE_TURN", "on"), ("HARKROOM_WORK_PULL", "true")],
            Some(&off),
        );
        assert!(s.wake_turn.on && s.work_pull.on);
        let s = read(&[("HARKROOM_WAKE_TURN", "1")], Some(&on));
        assert_eq!((s.wake_turn.on, s.wake_turn.source), (false, Source::Env));
    }

    #[test]
    fn blank_env_counts_as_absent() {
        let on = cfg(json!({"wakeTurn": true}));
        let s = read(&[("HARKROOM_WAKE_TURN", "  ")], Some(&on));
        assert_eq!((s.wake_turn.on, s.wake_turn.source), (true, Source::Config));
    }

    #[test]
    fn log_line_names_the_source() {
        let s = read(
            &[("HARKROOM_WORK_PULL", "on")],
            Some(&cfg(json!({"wakeTurn": true}))),
        );
        assert_eq!(
            s.log_line(),
            "스위치: 깨움 넘기기 켬(operator.json) · 좁히지 않은 잡기 켬(env)"
        );
    }

    #[test]
    fn runner_value_is_what_the_runner_parses() {
        assert!(crate::wake_forward::enabled(Some(wake_turn_env_value(
            true
        ))));
        assert!(!crate::wake_forward::enabled(Some(wake_turn_env_value(
            false
        ))));
    }
}
