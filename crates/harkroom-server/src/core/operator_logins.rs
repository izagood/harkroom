//! C4 — 오퍼레이터가 hello(와 붙어 있는 동안의 `capabilities`)로 「이 기기에 깔린 하네스」를 올리면, 깔린 하네스마다
//! **기기 로그인 줄**(`exec_credential` 의 `kind = 'local'` + `operator_id` = 그 기기 + 하네스 하나)을 세운다.
//!
//! 기기 로그인 줄의 꼴·고르기는 이미 있다(스키마 238, 판정 `judge` 기기 검사, 단계 고르기 `fits`) — 줄을 세우는 길만 없었다.
//! 줄이 서면 주인은 하네스마다(예: codex 로그인은 3단계, claude 로그인은 1단계) 다른 단계에 둘 수 있다.
//!
//! - **받는 것은 `capabilities.harnesses[h].installed == true` 뿐이다.** 하네스는 [`LOGIN_HARNESSES`] 의 글자만, 값은 정확히
//!   `true` 만 받는다. `loggedIn` 은 보지 않는다 — 그것은 기본 자리(`~/.codex/auth.json` 등)의 파일만 보는데 러너는 계정별 홈을
//!   쓰므로 틀린 「없음」이 난다. 로그인이 끊긴 기기는 턴 결말(C1a 판정)로 넘어간다.
//! - **옛 Local 줄(기기 없는 로컬 줄)은 그대로 둔다**(D9). 옮기지도 지우지도 않는다.
//! - 줄 이름은 서버가 짓는다(`<하네스> login <6자>`) — 기기 이름·주인 이름을 넣지 않는다(채널 멤버에게 보인다).
//! - 오퍼레이터는 **제 줄만** 세운다: `operator_id` 는 인증된 연결의 오퍼레이터, 폐기된 기기·주인 없는 기기에는 세우지 않는다.
//!   주인은 트리거(238)가 기기 주인으로 채운다. (주인, 하네스, 기기)마다 하나(유일 색인 `exec_credential_login_uniq`) — 하네스가
//!   고정 목록이라 한 기기의 줄은 주인 하나에 [`LOGIN_HARNESSES`] 개를 넘지 않는다.
//! - **지우지 않는다.** 하네스를 지운 기기의 줄도 남는다(풀 줄과 같다) — 지우면 허용 목록에서 같이 빠져 에이전트가 막힌다.
//! - **허용 목록에 넣지 않는다.** 줄이 서는 것만으로는 아무 에이전트도 그 줄로 돌지 않는다 — 주인이 넣는다(넣기는 그 기기
//!   주인만, [`super::exec_credential`]).
//! - 로그에 기기 id·하네스 말고 다른 것을 적지 않는다.
use super::exec_credential::KEY_HARNESSES;
use super::operator_hub::OperatorHub;
use crate::write::{AuditEntry, record_audit};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

/// 기기 로그인 줄을 세우는 하네스 — 키 줄이 받는 하네스와 같다(러너가 부를 수 있는 여섯, 오퍼레이터 `HARNESS_BINARIES`).
pub const LOGIN_HARNESSES: &[&str] = KEY_HARNESSES;

/// 이 일꾼이 쓰는 권한 — 풀 이름 일꾼(CR4)과 같은 것이다(새 GRANT 없음).
pub const LOGIN_REPORT_PRIVILEGES: &[(&str, &str)] = super::operator_pools::POOL_REPORT_PRIVILEGES;

/// 한 오퍼레이터의 `capabilities` 다시 올림을 이 간격 안에서는 하나만 본다(hello 는 늘 본다).
pub const REREPORT_MIN_GAP: Duration = Duration::from_secs(10);

/// 깔린 하네스를 싣는 프레임 — 붙을 때의 `hello` 와 붙어 있는 동안의 `capabilities`. 둘 다 `capabilities.harnesses` 를 읽는다.
pub fn is_login_report(frame: &Map<String, Value>) -> bool {
    matches!(
        frame.get("type").and_then(Value::as_str),
        Some("hello" | "capabilities")
    )
}

/// 프레임의 `capabilities.harnesses` → 깔린 하네스 목록([`LOGIN_HARNESSES`] 순서). `installed` 가 정확히 `true` 인 것만.
pub fn installed_harnesses(frame: &Map<String, Value>) -> Vec<&'static str> {
    let Some(by_harness) = frame
        .get("capabilities")
        .and_then(|c| c.get("harnesses"))
        .and_then(Value::as_object)
    else {
        return vec![];
    };
    LOGIN_HARNESSES
        .iter()
        .copied()
        .filter(|h| {
            by_harness
                .get(*h)
                .and_then(|v| v.get("installed"))
                .is_some_and(|v| *v == Value::Bool(true))
        })
        .collect()
}

/// 줄 하나 세우기. `$1` = 오퍼레이터, `$2` = 하네스. 이미 있는 (주인, 하네스, 기기)이거나 지은 줄 이름이 겹치면 아무것도
/// 하지 않는다(다음 hello 가 다시 본다). 주인(`owner_account_id`)은 트리거가 기기 주인으로 채운다.
pub const LOGIN_INSERT_SQL: &str = "insert into exec_credential (name, kind, harnesses, operator_id, created_by) \
     select $2::text || ' login ' || substr(md5(gen_random_uuid()::text), 1, 6), 'local', array[$2::text], o.id, o.owner_account_id \
       from operator o \
      where o.id = $1::uuid and o.revoked_at is null and o.owner_account_id is not null \
        and not exists (select 1 from exec_credential c \
                         where c.kind = 'local' and c.operator_id = o.id \
                           and c.owner_account_id = o.owner_account_id and c.harnesses = array[$2::text]) \
     on conflict do nothing \
     returning id::text";

/// 깔린 하네스마다 줄을 세운다(없을 때만). 새로 세운 줄의 id 를 돌려준다.
pub async fn record(
    pool: &PgPool,
    operator_id: &str,
    harnesses: &[&str],
) -> Result<Vec<String>, sqlx::Error> {
    let mut made = vec![];
    if !super::msg_read::is_uuid(operator_id) {
        return Ok(made);
    }
    for h in harnesses {
        // 부르는 쪽이 이미 걸렀어도 여기서 다시 본다 — 이 값은 그대로 표에 들어간다.
        if !LOGIN_HARNESSES.contains(h) {
            continue;
        }
        let id: Option<String> = sqlx::query_scalar(LOGIN_INSERT_SQL)
            .bind(operator_id)
            .bind(*h)
            .fetch_optional(pool)
            .await?;
        made.extend(id);
    }
    Ok(made)
}

/// 다시 올림을 볼지 — 앞에 본 때에서 [`REREPORT_MIN_GAP`] 이 지났거나 처음이면 보고, 본 때를 적는다.
fn rereport_due(seen: &mut HashMap<String, Instant>, operator_id: &str, now: Instant) -> bool {
    if seen
        .get(operator_id)
        .is_some_and(|t| now.saturating_duration_since(*t) < REREPORT_MIN_GAP)
    {
        return false;
    }
    if seen.len() >= 4096 {
        seen.retain(|_, t| now.saturating_duration_since(*t) < REREPORT_MIN_GAP);
    }
    seen.insert(operator_id.to_owned(), now);
    true
}

/// 일꾼을 띄운다 — 허브의 hello·`capabilities` 프레임을 받아 적는다. 권한이 없으면 이 기능만 끈다.
pub fn spawn(write: PgPool, hub: OperatorHub) {
    let mut frames = hub.subscribe_frames();
    tokio::spawn(async move {
        match crate::write::missing_in(&write, LOGIN_REPORT_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => {}
            Ok(m) => {
                eprintln!("core: device login lines off (missing {})", m.join(", "));
                return;
            }
            Err(_) => {
                eprintln!("core: device login lines off (privilege check failed)");
                return;
            }
        }
        let mut seen: HashMap<String, Instant> = HashMap::new();
        loop {
            let (operator_id, frame) = match frames.recv().await {
                Ok(f) => f,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            };
            if !is_login_report(&frame) {
                continue;
            }
            if frame.get("type").and_then(Value::as_str) != Some("hello")
                && !rereport_due(&mut seen, &operator_id, Instant::now())
            {
                continue;
            }
            let harnesses = installed_harnesses(&frame);
            if harnesses.is_empty() {
                continue;
            }
            match record(&write, &operator_id, &harnesses).await {
                Ok(made) => {
                    for id in made {
                        record_audit(
                            &write,
                            AuditEntry {
                                action: "exec.credential.reported",
                                actor_id: None,
                                actor_handle: None,
                                target: Some(&id),
                                ip: None,
                                detail: json!({ "kind": "local", "operatorId": operator_id }),
                            },
                        )
                        .await;
                    }
                }
                Err(_) => eprintln!("core: device login line write failed"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn only_known_harnesses_with_installed_exactly_true_are_read() {
        let f = frame(
            json!({"type": "hello", "capabilities": {"agentIds": [], "harnesses": {
                "claude-code": {"installed": true, "loggedIn": true},
                "codex": {"installed": true, "loggedIn": false},
                "opencode": {"installed": false, "loggedIn": true},
                "kilo": {"installed": "true"},
                "pi": {"installed": 1},
                "omp": {},
                "gemini": {"installed": true},
                "__proto__": {"installed": true},
                "claude": {"installed": true}
            }}}),
        );
        assert_eq!(installed_harnesses(&f), vec!["claude-code", "codex"]);
    }

    #[test]
    fn logged_in_alone_does_not_make_a_line() {
        let f = frame(
            json!({"type": "capabilities", "capabilities": {"harnesses": {
                "codex": {"installed": false, "loggedIn": true}
            }}}),
        );
        assert!(installed_harnesses(&f).is_empty());
    }

    #[test]
    fn missing_or_misshapen_field_reads_as_nothing() {
        for v in [
            json!({"type": "hello"}),
            json!({"type": "hello", "capabilities": null}),
            json!({"type": "hello", "capabilities": {"harnesses": ["codex"]}}),
            json!({"type": "hello", "capabilities": {"harnesses": {"codex": true}}}),
            json!({"type": "hello", "capabilities": "codex"}),
            // 맨 위 칸에 실려도 읽지 않는다 — `capabilities` 안만 본다.
            json!({"type": "hello", "harnesses": {"codex": {"installed": true}}}),
        ] {
            assert!(installed_harnesses(&frame(v)).is_empty());
        }
    }

    #[test]
    fn hello_and_capabilities_frames_are_login_reports() {
        assert!(is_login_report(&frame(json!({"type": "hello"}))));
        assert!(is_login_report(&frame(json!({"type": "capabilities"}))));
        for t in ["status", "account.pools", "capability", ""] {
            assert!(!is_login_report(&frame(json!({"type": t}))), "{t}");
        }
        assert!(!is_login_report(&frame(json!({}))));
    }

    #[test]
    fn rereport_is_seen_at_most_once_per_gap_per_operator() {
        let mut seen = HashMap::new();
        let t0 = Instant::now();
        assert!(rereport_due(&mut seen, "op1", t0));
        assert!(!rereport_due(&mut seen, "op1", t0 + Duration::from_secs(3)));
        assert!(rereport_due(&mut seen, "op2", t0 + Duration::from_secs(3)));
        assert!(rereport_due(&mut seen, "op1", t0 + REREPORT_MIN_GAP));
    }

    #[test]
    fn insert_is_bound_to_the_live_owned_device_and_names_carry_no_device_or_owner() {
        assert!(LOGIN_INSERT_SQL.contains("o.id = $1::uuid and o.revoked_at is null"));
        assert!(LOGIN_INSERT_SQL.contains("o.owner_account_id is not null"));
        assert!(LOGIN_INSERT_SQL.contains("'local', array[$2::text], o.id"));
        assert!(LOGIN_INSERT_SQL.contains("on conflict do nothing"));
        // 옛 Local 줄(기기 없음)은 건드리지 않는다 — 넣기만 하고, 같은 기기·주인·하네스 줄만 「이미 있음」으로 본다.
        assert!(LOGIN_INSERT_SQL.contains("c.operator_id = o.id"));
        assert!(!LOGIN_INSERT_SQL.contains("update "));
        assert!(!LOGIN_INSERT_SQL.contains("delete "));
        // 줄 이름을 짓는 식에 기기·주인이 없다.
        let name_expr = LOGIN_INSERT_SQL
            .split("select ")
            .nth(1)
            .and_then(|s| s.split(", 'local'").next())
            .unwrap();
        assert!(!name_expr.contains("o."));
        assert!(name_expr.contains("$2::text"));
        // 하네스 목록은 키 줄이 받는 것과 같다.
        assert_eq!(LOGIN_HARNESSES, KEY_HARNESSES);
    }
}
