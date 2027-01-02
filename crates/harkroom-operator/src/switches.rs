//! 켜는 값(스위치)을 env 와 `operator.json` 에서 읽는다(EE2).
//!
//! 깨움 넘기기(`HARKROOM_WAKE_TURN`)·좁히지 않은 잡기(`HARKROOM_WORK_PULL`)는 env 로만 켤 수 있었다. 오퍼레이터는 앱과 따로 사는
//! 프로세스라 env 는 **띄운 쪽이 그때 갖고 있던 값**이다 — 앱이 판올림 뒤 스스로 다시 뜨면 로그인 세션의 값을 못 물려받아
//! 스위치가 조용히 꺼졌다. 그래서 이 커뮤니티의 `operator.json`(판올림·재시작에도 남는다)에서도 읽는다.
//!
//! - **env 가 있으면 env 가 이긴다**(빈 값은 없는 것으로 친다). env 값의 뜻은 전과 같다 — 켜는 낱말이 아니면 꺼짐이다.
//! - env 가 없으면 `operator.json` 최상위의 `wakeTurn`·`workPull` 이 **`true` 일 때만** 켠다(`commandHook` 과 같은 꼴).
//!   못 읽은 파일·다른 꼴의 값은 꺼짐이다.
//! - 풀 기본값(`HARKROOM_POOL_DEFAULT`·`poolDefault`)도 같은 규칙으로 읽는다. 켜면 로컬 설정에 `runnerPool` 을 **안 적은** 에이전트도
//!   풀로 돈다(러너를 상주시키지 않고 일이 올 때만 띄운다). `runnerPool: false` 를 적은 에이전트는 예외로 상주한다
//!   (`local_agents.rs` `runner_pool_choice`). 러너에는 따로 넘기지 않는다 — 에이전트마다 정해진 풀 여부가 이미 넘어간다.
//! - 풀 기본값을 env 에도 설정에도 안 적었으면 이 판의 기본([`POOL_DEFAULT_BUILT_IN`])인데, **깨움으로 풀 러너를 띄울 줄 안다고 밝힌
//!   서버에 붙었을 때만** 켠다([`PoolDefault`]). 깨움이 없는 옛 서버에서는 내려간 러너가 훑기 때만 일을 집는다. 밝히지 않으면
//!   모르는 것으로 보고 상주한다. 끄려면 env `off` 나 `"poolDefault": false` 를 적는다. 적은 값과 에이전트의 `runnerPool` 은 서버와 상관없이 그대로 이긴다.
//! - 오퍼레이터가 **뜰 때 한 번** 읽는다. 러너에는 띄울 때마다 그 값을 명시해 넘긴다(`assignments.rs` `runner_env`) —
//!   오퍼레이터와 그 러너들이 늘 같은 값으로 돈다. 파일을 고친 뒤에는 오퍼레이터를 다시 띄워야 한다(판올림 때는 저절로 다시 뜬다).

use serde_json::{Map, Value};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// `operator.json` 의 깨움 넘기기 칸.
pub const WAKE_TURN_KEY: &str = "wakeTurn";
/// `operator.json` 의 좁히지 않은 잡기 칸.
pub const WORK_PULL_KEY: &str = "workPull";
/// `operator.json` 의 풀 기본값 칸.
pub const POOL_DEFAULT_KEY: &str = "poolDefault";
/// 풀 기본값 env — `on` 일 때만 켠다.
pub const POOL_DEFAULT_ENV: &str = "HARKROOM_POOL_DEFAULT";

/// env 에도 `operator.json` 에도 안 적었을 때의 풀 기본값 — 서버가 깨움을 밝혔을 때만 쓰인다([`PoolDefault`]).
pub const POOL_DEFAULT_BUILT_IN: bool = true;

/// 지금 붙은 서버까지 본 풀 기본값. 복사본은 같은 값을 본다.
#[derive(Clone, Debug)]
pub struct PoolDefault {
    /// 사람이 적은 값(env·설정). 있으면 서버를 보지 않는다.
    written: Option<bool>,
    built_in: bool,
    /// 마지막으로 붙은 서버가 깨움으로 풀 러너를 띄울 줄 안다고 밝혔는가. 붙기 전에는 아니다.
    server_wakes: Arc<AtomicBool>,
}

impl PoolDefault {
    pub fn new(switch: Switch, built_in: bool) -> Self {
        Self {
            written: (switch.source != Source::Default).then_some(switch.on),
            built_in,
            server_wakes: Arc::default(),
        }
    }

    pub fn on(&self) -> bool {
        self.written
            .unwrap_or_else(|| self.built_in && self.server_wakes.load(Ordering::SeqCst))
    }

    /// 서버에 붙을 때마다 그 서버가 밝힌 것을 적는다. 풀 기본값이 바뀌었으면 `true` — 부른 쪽이 로컬 칸을 다시 읽는다.
    pub fn server_said(&self, wakes: bool) -> bool {
        let was = self.on();
        self.server_wakes.store(wakes, Ordering::SeqCst);
        was != self.on()
    }
}

/// env 값의 뜻 — `on` 만 켜짐이다(깨움 넘기기와 같다). 그 밖의 값·없음은 꺼짐.
pub fn pool_default_enabled(raw: Option<&str>) -> bool {
    raw.map(str::trim) == Some("on")
}
/// `operator.json` 의 지금 안 쓰는 하네스(opencode·kilo·pi·omp) 칸 — env 이름은 [`harkroom_accounts::EXTRA_HARNESSES_ENV`].
pub const EXTRA_HARNESSES_KEY: &str = "extraHarnesses";

/// 값이 어디서 왔는가(기동 로그에 적는다).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Env,
    Config,
    /// 어디에도 없다 — 기본(꺼짐. 풀 기본값만 [`POOL_DEFAULT_BUILT_IN`] 을 따른다).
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
    /// 풀 기본값 — 켜면 `runnerPool` 을 안 적은 에이전트도 풀이다. 여기에는 **적은 값**만 담긴다: 안 적었으면 `on` 을 쓰지 말고
    /// [`PoolDefault`] 로 읽는다.
    pub pool_default: Switch,
    pub extra_harnesses: Switch,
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
            pool_default: resolve(
                env(POOL_DEFAULT_ENV).as_deref(),
                config,
                POOL_DEFAULT_KEY,
                pool_default_enabled,
            ),
            extra_harnesses: resolve(
                env(harkroom_accounts::EXTRA_HARNESSES_ENV).as_deref(),
                config,
                EXTRA_HARNESSES_KEY,
                harkroom_accounts::extra_harnesses_enabled,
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
        // 안 적었으면 이 판의 기본인데, 켜지는지는 붙는 서버에 달렸다 — 뜰 때는 그 조건까지만 적는다.
        let pool = if self.pool_default.source == Source::Default && POOL_DEFAULT_BUILT_IN {
            "켬(기본, 깨움을 밝힌 서버에서만)".to_string()
        } else {
            one(self.pool_default)
        };
        format!(
            "스위치: 깨움 넘기기 {} · 좁히지 않은 잡기 {} · 풀 기본값 {} · 안 쓰는 하네스 {}",
            one(self.wake_turn),
            one(self.work_pull),
            pool,
            one(self.extra_harnesses)
        )
    }
}

/// 러너에 넘기는 `HARKROOM_WAKE_TURN` 값 — 늘 명시한다(러너는 `on` 만 켜짐으로 읽는다).
pub fn wake_turn_env_value(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// 러너에 넘기는 [`harkroom_accounts::EXTRA_HARNESSES_ENV`] 값 — 늘 명시한다.
pub fn extra_harnesses_env_value(on: bool) -> &'static str {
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
        assert_eq!(
            (s.pool_default.on, s.pool_default.source),
            (false, Source::Default)
        );
        let empty = cfg(json!({"communities": {}}));
        assert_eq!(read(&[], Some(&empty)), s);
    }

    #[test]
    fn extra_harnesses_follow_the_same_rule() {
        let off = read(&[], None).extra_harnesses;
        assert_eq!((off.on, off.source), (false, Source::Default));
        let c = cfg(json!({"extraHarnesses": true}));
        let by_file = read(&[], Some(&c)).extra_harnesses;
        assert_eq!((by_file.on, by_file.source), (true, Source::Config));
        let env = |v| read(&[("HARKROOM_EXTRA_HARNESSES", v)], Some(&c)).extra_harnesses;
        assert!(env("on").on);
        assert!(!env("off").on);
        for on in [true, false] {
            assert_eq!(
                harkroom_accounts::extra_harnesses_enabled(Some(extra_harnesses_env_value(on))),
                on
            );
        }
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
    fn pool_default_reads_env_then_config() {
        // 설정의 `true` 만 켠다.
        let s = read(&[], Some(&cfg(json!({"poolDefault": true}))));
        assert_eq!(
            (s.pool_default.on, s.pool_default.source),
            (true, Source::Config)
        );
        assert!(!s.wake_turn.on && !s.work_pull.on);
        for v in [json!("on"), json!(1), json!(false), json!(null)] {
            let s = read(&[], Some(&cfg(json!({"poolDefault": v}))));
            assert!(!s.pool_default.on, "{v}");
        }
        // env 는 `on` 만 켜짐이고 설정을 이긴다(양쪽으로).
        let s = read(&[("HARKROOM_POOL_DEFAULT", "on")], None);
        assert_eq!(
            (s.pool_default.on, s.pool_default.source),
            (true, Source::Env)
        );
        for v in ["off", "1", "true", "shadow"] {
            let s = read(
                &[("HARKROOM_POOL_DEFAULT", v)],
                Some(&cfg(json!({"poolDefault": true}))),
            );
            assert_eq!(
                (s.pool_default.on, s.pool_default.source),
                (false, Source::Env),
                "{v}"
            );
        }
    }

    #[test]
    fn built_in_pool_default_needs_a_server_that_wakes() {
        let of = |env: &[(&str, &str)], c: Value| {
            PoolDefault::new(read(env, Some(&cfg(c))).pool_default, true)
        };
        // 안 적었으면: 붙기 전·밝히지 않은 서버는 상주, 밝힌 서버만 풀.
        let p = of(&[], json!({}));
        assert!(!p.on());
        assert!(!p.server_said(false) && !p.on());
        let seen_elsewhere = p.clone();
        assert!(p.server_said(true) && p.on() && seen_elsewhere.on());
        assert!(!p.server_said(true), "같은 말이면 바뀐 것이 없다");
        // 옛 서버로 되돌아가면 다시 상주다.
        assert!(p.server_said(false) && !p.on());
        // 적은 값은 어느 서버에서든 그대로다.
        for (env, c, want) in [
            (vec![], json!({"poolDefault": true}), true),
            (vec![], json!({"poolDefault": false}), false),
            (vec![("HARKROOM_POOL_DEFAULT", "on")], json!({}), true),
            (vec![("HARKROOM_POOL_DEFAULT", "off")], json!({}), false),
            (
                vec![("HARKROOM_POOL_DEFAULT", "1")],
                json!({"poolDefault": true}),
                false,
            ),
        ] {
            let p = of(&env, c);
            for server in [false, true] {
                assert!(!p.server_said(server));
                assert_eq!(p.on(), want);
            }
        }
        // 이 판의 기본이 꺼짐이면 서버가 밝혀도 꺼짐이다.
        let p = PoolDefault::new(read(&[], None).pool_default, false);
        assert!(!p.server_said(true) && !p.on());
    }

    /// 이 판의 기본으로 에이전트 칸까지 — 안 적으면 풀, 끄는 길 셋(env·설정·에이전트)은 상주, 깨움을 밝히지 않은 서버는 상주.
    #[test]
    fn this_build_pools_unless_something_turns_it_off() {
        let pooled = |env: &[(&str, &str)], c: Value, server_wakes: bool, agent: Value| {
            let p = PoolDefault::new(read(env, Some(&cfg(c))).pool_default, POOL_DEFAULT_BUILT_IN);
            p.server_said(server_wakes);
            crate::community::local_agent_of(&agent, p.on()).pool
        };
        let env_off = [(POOL_DEFAULT_ENV, "off")];
        let plain = || json!({"workingDir": "/w"});
        assert!(pooled(&[], json!({}), true, plain()));
        assert!(!pooled(&[], json!({}), false, plain()), "옛 서버");
        assert!(!pooled(&env_off, json!({}), true, plain()));
        assert!(!pooled(
            &env_off,
            json!({"poolDefault": true}),
            true,
            plain()
        ));
        assert!(!pooled(&[], json!({"poolDefault": false}), true, plain()));
        assert!(!pooled(&[], json!({}), true, json!({"runnerPool": false})));
        // 에이전트가 적은 것은 끈 기본값도 이긴다.
        assert!(pooled(
            &env_off,
            json!({}),
            false,
            json!({"runnerPool": true})
        ));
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
            "스위치: 깨움 넘기기 켬(operator.json) · 좁히지 않은 잡기 켬(env) · 풀 기본값 켬(기본, 깨움을 밝힌 서버에서만) · 안 쓰는 하네스 끔(기본)"
        );
        // 적은 값은 적은 대로 찍힌다.
        let off = cfg(json!({"poolDefault": false}));
        let line = read(&[], Some(&off)).log_line();
        assert!(line.contains("풀 기본값 끔(operator.json)"), "{line}");
        let line = read(&[("HARKROOM_POOL_DEFAULT", "off")], None).log_line();
        assert!(line.contains("풀 기본값 끔(env)"), "{line}");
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
