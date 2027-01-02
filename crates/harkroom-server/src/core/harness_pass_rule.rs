//! 하네스 통과 기록의 판 규칙(순수) — 한 줄이 어느 판을 통과로 치는지와, 줄 하나가 적힐 수 있는 꼴인지. DB 길은 [`super::harness_pass`].
use serde_json::{Value, json};
use std::fmt;

/// 통과한 것 — 명령을 실행하기 전에 판정에 묻는 연결 / 1단계(조사) / 2단계(작업).
pub const ITEMS: [&str; 3] = ["bridge", "stage1", "stage2"];
pub const OSES: [&str; 2] = ["macos", "linux"];
pub const MAX_TESTED: usize = 16;
pub const MAX_BLOCKED: usize = 32;

const CLAUDE: &str = "claude-code";
/// 이보다 낮은 Claude 판은 기록할 수 없다.
const CLAUDE_FLOOR: Version = Version([2, 1, 295]);

/// 아는 하네스인가.
pub fn known(harness: &str) -> bool {
    matches!(harness, CLAUDE | "codex") || super::extra_harness::EXTRA_HARNESSES.contains(&harness)
}

/// `2.1.295` 꼴만 판이다. 꼬리가 붙은 판(`-alpha.1`)이나 숫자가 셋이 아닌 것은 모르는 판이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    pub fn parse(raw: &str) -> Option<Version> {
        let mut out = [0; 3];
        let mut parts = raw.split('.');
        for slot in &mut out {
            let p = parts.next()?;
            let plain = !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
            // 앞에 0 을 붙인 글자는 받지 않는다 — 한 판은 글자도 하나다.
            if !plain || (p.len() > 1 && p.starts_with('0')) {
                return None;
            }
            *slot = p.parse().ok()?;
        }
        parts.next().is_none().then_some(Version(out))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c] = self.0;
        write!(f, "{a}.{b}.{c}")
    }
}

/// 어느 판이 통과인가. 막은 판을 가장 먼저 본다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// 이 판부터. 없으면 시험한 판만이다.
    pub min: Option<Version>,
    pub tested: Vec<Version>,
    pub blocked: Vec<Version>,
}

impl Rule {
    pub fn allows(&self, v: Version) -> bool {
        !self.blocked.contains(&v)
            && (self.tested.contains(&v) || self.min.is_some_and(|min| v >= min))
    }

    /// 표의 글자들 → 규칙. 하나라도 판이 아니면 `None` 이고, 그 줄은 아무 판도 통과시키지 않는다.
    pub fn read(min: Option<&str>, tested: &[String], blocked: &[String]) -> Option<Rule> {
        let all = |list: &[String]| -> Option<Vec<Version>> {
            list.iter().map(|v| Version::parse(v)).collect()
        };
        Some(Rule {
            min: match min {
                Some(m) => Some(Version::parse(m)?),
                None => None,
            },
            tested: all(tested)?,
            blocked: all(blocked)?,
        })
    }
}

/// 기록 한 줄에 적을 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub harness: String,
    pub os: String,
    pub item: String,
    pub adapter: i32,
    pub rule: Rule,
    /// 시험 결과 글과 검토 글.
    pub test: String,
    pub review: String,
}

pub fn words(list: &[Version]) -> Vec<String> {
    list.iter().map(Version::to_string).collect()
}

impl Line {
    pub fn to_json(&self) -> Value {
        json!({
            "harness": self.harness, "os": self.os, "item": self.item, "adapter": self.adapter,
            "minVersion": self.rule.min.map(|v| v.to_string()),
            "tested": words(&self.rule.tested), "blocked": words(&self.rule.blocked),
            "testMessageId": self.test, "reviewMessageId": self.review,
        })
    }

    /// 요청 인자와 요청 줄이 같은 꼴을 쓴다. `Err` 는 까닭이다.
    pub fn parse(v: &Value) -> Result<Line, String> {
        const KEYS: [&str; 9] = [
            "harness",
            "os",
            "item",
            "adapter",
            "minVersion",
            "tested",
            "blocked",
            "testMessageId",
            "reviewMessageId",
        ];
        let o = v.as_object().ok_or("arguments must be an object")?;
        if let Some(k) = o.keys().find(|k| !KEYS.contains(&k.as_str())) {
            return Err(format!("unknown field {k}"));
        }
        let text = |k: &str| {
            o.get(k)
                .and_then(Value::as_str)
                .ok_or(format!("{k} must be text"))
        };
        let one_of = |k: &str, ok: &dyn Fn(&str) -> bool| match text(k)? {
            t if ok(t) => Ok(t.to_owned()),
            _ => Err(format!("{k} is not a known value")),
        };
        let id = |k: &str| match text(k)? {
            t if crate::lists::is_zod_uuid(t) => Ok(t.to_ascii_lowercase()),
            _ => Err(format!("{k} must be a message id")),
        };
        let version = |k: &str, v: &Value| {
            let v = v.as_str().and_then(Version::parse);
            v.ok_or(format!("{k} takes versions like 1.2.3"))
        };
        let versions = |k: &str, max: usize| -> Result<Vec<Version>, String> {
            let list = match o.get(k) {
                None => return Ok(Vec::new()),
                Some(v) => v.as_array().ok_or(format!("{k} must be a list"))?,
            };
            if list.len() > max {
                return Err(format!("{k} takes up to {max} versions"));
            }
            let mut out = list
                .iter()
                .map(|v| version(k, v))
                .collect::<Result<Vec<_>, _>>()?;
            out.sort_unstable();
            out.dedup();
            Ok(out)
        };
        let adapter = o.get("adapter").and_then(Value::as_i64);
        let line = Line {
            harness: one_of("harness", &known)?,
            os: one_of("os", &|t| OSES.contains(&t))?,
            item: one_of("item", &|t| ITEMS.contains(&t))?,
            adapter: adapter
                .and_then(|a| i32::try_from(a).ok())
                .filter(|a| *a > 0)
                .ok_or("adapter must be a positive number")?,
            rule: Rule {
                min: match o.get("minVersion") {
                    None | Some(Value::Null) => None,
                    Some(v) => Some(version("minVersion", v)?),
                },
                tested: versions("tested", MAX_TESTED)?,
                blocked: versions("blocked", MAX_BLOCKED)?,
            },
            test: id("testMessageId")?,
            review: id("reviewMessageId")?,
        };
        line.check()?;
        Ok(line)
    }

    fn check(&self) -> Result<(), &'static str> {
        let Rule {
            min,
            tested,
            blocked,
        } = &self.rule;
        if tested.is_empty() {
            return Err("tested needs at least one version");
        }
        if tested.iter().any(|v| blocked.contains(v)) {
            return Err("a version cannot be both tested and blocked");
        }
        if self.harness == CLAUDE && tested.iter().any(|v| *v < CLAUDE_FLOOR) {
            return Err("this Claude version is too old to be recorded");
        }
        if let Some(min) = min {
            // 「이 판부터」는 Claude 만이다. 나머지는 시험한 판만 통과한다.
            if self.harness != CLAUDE {
                return Err("minVersion is only for claude-code; list the tested versions");
            }
            if !tested.contains(min) || tested.iter().any(|v| v < min) {
                return Err("minVersion must be the lowest tested version");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    pub fn sample(harness: &str, tested: &[&str]) -> Value {
        json!({
            "harness": harness, "os": "macos", "item": "bridge", "adapter": 1, "tested": tested,
            "testMessageId": "11111111-1111-4111-8111-11111111aaaa",
            "reviewMessageId": "22222222-2222-4222-8222-22222222aaaa",
        })
    }

    #[test]
    fn only_plain_three_part_versions_are_versions() {
        assert_eq!(v("2.1.295").to_string(), "2.1.295");
        assert!(v("2.1.1000") > v("2.1.295") && v("2.10.0") > v("2.9.9"));
        for bad in [
            "",
            "2",
            "2.1",
            "2.1.3.4",
            "2.1.x",
            "v2.1.3",
            "2.1.3-alpha.1",
            "2.1.3 ",
            "02.1.3",
            "2..3",
            "+2.1.3",
            "2.1.99999999999",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_blocked_version_wins_over_the_minimum() {
        let mut r = Rule {
            min: Some(v("2.1.300")),
            tested: vec![v("2.1.300")],
            blocked: vec![v("2.1.310")],
        };
        assert!(r.allows(v("2.1.300")) && r.allows(v("2.1.311")));
        assert!(!r.allows(v("2.1.299")) && !r.allows(v("2.1.310")));
        r.min = None;
        assert!(r.allows(v("2.1.300")) && !r.allows(v("2.1.311")));
        r.blocked.push(v("2.1.300"));
        assert!(!r.allows(v("2.1.300")));
    }

    #[test]
    fn a_line_survives_its_json() {
        let mut j = sample("claude-code", &["2.1.300", "2.1.298"]);
        j["minVersion"] = json!("2.1.298");
        j["blocked"] = json!(["2.1.299"]);
        let line = Line::parse(&j).unwrap();
        assert_eq!(Line::parse(&line.to_json()), Ok(line));
    }

    #[test]
    fn lines_that_cannot_be_recorded() {
        let with = |k: &str, val: Value| {
            let mut j = sample("claude-code", &["2.1.300"]);
            j[k] = val;
            j
        };
        for bad in [
            sample("claude-code", &[]),
            sample("claude-code", &["2.1.294"]),
            sample("claude", &["2.1.300"]),
            with("minVersion", json!("2.1.299")),
            with("minVersion", json!("2.1.301")),
            with("blocked", json!(["2.1.300"])),
            with("blocked", json!("2.1.300")),
            with("os", json!("windows")),
            with("item", json!("stage3")),
            with("adapter", json!(0)),
            with("adapter", json!("1")),
            with("testMessageId", json!("x")),
            with("value", json!("on")),
        ] {
            assert!(Line::parse(&bad).is_err(), "{bad}");
        }
        let mut codex = sample("codex", &["0.154.0"]);
        assert!(Line::parse(&codex).is_ok());
        codex["minVersion"] = json!("0.154.0");
        assert!(Line::parse(&codex).is_err());
    }

    #[test]
    fn a_row_with_an_unreadable_version_passes_nothing() {
        let t = ["2.1.300".to_owned()];
        assert!(Rule::read(None, &t, &[]).is_some());
        assert!(Rule::read(Some("new"), &t, &[]).is_none());
        assert!(Rule::read(None, &t, &["2.1".to_owned()]).is_none());
    }
}
