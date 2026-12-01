//! 이벤트 허브 — 프로세스 안 팬아웃(TS `events.ts` 의 `emitEvent`/`onEvent`)과 outbox 공급(TS `eventBus.ts`).
//!
//! - 받는 사람 판정(`visible_to`)과 outbox 모양 검사(`to_workspace_event`)의 표는 `golden/events.json` 이고, 그 파일이 TS 의
//!   `EVENT_VISIBILITY`·`AUDIENCE_TYPES`·`ACCOUNT_TYPES`·`EVENT_BUS_TYPES` 와 같은지는 `packages/server/test/rustEventGolden.test.ts` 가 본다.
//! - outbox 는 TS 와 같이 **알림이 온 순서대로 하나씩** 다시 읽는다(알림 순서 = 커밋 순서, id 순서는 아니다).
//! - 허브는 `tokio::sync::broadcast` 다. 느린 소켓이 밀려 이벤트를 놓치면(`Lagged`) 그 소켓을 닫는다 — 조용히 빠진 채 남기보다
//!   다시 붙어 새로 읽게 한다(TS 는 동기 emit 이라 이 경우가 없다).
use serde_json::Value;
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use tokio::sync::broadcast;

pub const EVENT_OUTBOX_CHANNEL: &str = harkroom_bus::EVENT_OUTBOX_CHANNEL;
/// TS 가 낸 이벤트의 채널(C6-α). Rust 리스너만 듣는다 — 출처 구분은 채널 이름뿐이다(`harkroom_bus::EVENT_OUTBOX_TS_CHANNEL`).
pub const EVENT_OUTBOX_TS_CHANNEL: &str = harkroom_bus::EVENT_OUTBOX_TS_CHANNEL;
/// Rust 리스너가 듣는 채널 — 자기(Rust 쓰기)와 TS 발행 둘 다. 한 세션의 알림은 채널이 달라도 커밋 순서대로 온다(PG 보장).
pub const LISTEN_CHANNELS: [&str; 2] = [EVENT_OUTBOX_CHANNEL, EVENT_OUTBOX_TS_CHANNEL];

/// 리스너 계측(TS `EventBusStats` 의 짝) — 받은 수·버린 수·마지막 지연(ms, `created_at` → 다시 읽은 시각, 같은 DB 시계).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListenerStats {
    pub received: u64,
    pub dropped: u64,
    /// 아직 받은 것이 없으면 `None`.
    pub last_lag_ms: Option<i64>,
}

static RECEIVED: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static LAST_LAG_MS: AtomicI64 = AtomicI64::new(-1);

/// 이 프로세스 outbox 리스너의 지금 계측.
pub fn listener_stats() -> ListenerStats {
    let lag = LAST_LAG_MS.load(Ordering::Relaxed);
    ListenerStats {
        received: RECEIVED.load(Ordering::Relaxed),
        dropped: DROPPED.load(Ordering::Relaxed),
        last_lag_ms: (lag >= 0).then_some(lag),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    Audience,
    Account,
    Everyone,
}

struct Tables {
    visibility: HashMap<String, Rule>,
    bus_all: HashSet<String>,
    bus_audience: HashSet<String>,
    bus_account: HashSet<String>,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../golden/events.json"))
            .expect("golden/events.json");
        let visibility = v["visibility"]
            .as_object()
            .expect("visibility")
            .iter()
            .map(|(k, r)| {
                let rule = match r.as_str() {
                    Some("audience") => Rule::Audience,
                    Some("account") => Rule::Account,
                    Some("everyone") => Rule::Everyone,
                    other => panic!("unknown rule {other:?}"),
                };
                (k.clone(), rule)
            })
            .collect();
        let set = |k: &str| -> HashSet<String> {
            v["bus"][k]
                .as_array()
                .expect(k)
                .iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        };
        Tables {
            visibility,
            bus_all: set("all"),
            bus_audience: set("audience"),
            bus_account: set("account"),
        }
    })
}

/// TS `visibleTo` — 모르는 종류는 아무에게도 보내지 않는다.
pub fn visible_to(e: &Value, account_id: &str) -> bool {
    let Some(ty) = e.get("type").and_then(Value::as_str) else {
        return false;
    };
    match tables().visibility.get(ty) {
        Some(Rule::Audience) => match e.get("audience") {
            Some(Value::String(s)) => s == "all",
            Some(Value::Array(a)) => a.iter().any(|x| x.as_str() == Some(account_id)),
            _ => false,
        },
        Some(Rule::Account) => e.get("accountId").and_then(Value::as_str) == Some(account_id),
        Some(Rule::Everyone) => true,
        None => false,
    }
}

/// TS `toWorkspaceEvent` — outbox 에서 읽은 값이 받아들일 꼴인가.
pub fn to_workspace_event(v: &Value) -> bool {
    let Some(o) = v.as_object() else { return false };
    let Some(ty) = o.get("type").and_then(Value::as_str) else {
        return false;
    };
    let t = tables();
    if !t.bus_all.contains(ty) {
        return false;
    }
    if t.bus_audience.contains(ty) {
        let ok = match o.get("audience") {
            Some(Value::String(s)) => s == "all",
            Some(Value::Array(a)) => a.iter().all(Value::is_string),
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    !t.bus_account.contains(ty) || o.get("accountId").is_some_and(Value::is_string)
}

#[derive(Clone)]
pub struct Hub {
    tx: broadcast::Sender<Arc<Value>>,
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

impl Hub {
    pub fn new() -> Self {
        Self {
            tx: broadcast::channel(4096).0,
        }
    }

    /// TS `emitEvent` — 듣는 소켓이 없으면 버려진다(TS 와 같다).
    pub fn emit(&self, e: Value) {
        let _ = self.tx.send(Arc::new(e));
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<Value>> {
        self.tx.subscribe()
    }
}

/// outbox 공급 — `LISTEN harkroom_event_outbox` + `harkroom_event_outbox_ts`(C6-α, TS 발행) → id 로 다시 읽어 모양을 보고 허브로.
/// 끊기면 다시 붙는다. 두 채널의 알림을 **온 순서대로 하나씩** 다시 읽는다 — 한 세션이 받는 알림 순서는 채널과 상관없이 커밋 순서다.
/// TS 가 낸 줄도 Rust 가 낸 줄과 같은 검사(`to_workspace_event`)와 같은 받는 사람 판정(`visible_to`, 쓰는 쪽이 계산한 audience 그대로)을 지난다.
///
/// 듣는 연결은 **풀 밖의 전용 연결**이다(`listen_url` 로 따로 연다). 읽기 풀에서 빌리면 그 하나를 늘 쥐어, 작은 풀(앞단 읽기 풀)에서는
/// 요청이 쓸 연결이 줄고 「연결을 쥔 채 같은 풀에 또 묻는」 길 하나로 요청이 시한까지 매달린다(C3a-2b 에서 드러남). 다시 읽기는 `pool` 로 한다.
pub fn spawn_outbox_listener(pool: PgPool, listen_url: String, hub: Hub) {
    tokio::spawn(async move {
        loop {
            let mut listener = match sqlx::postgres::PgListener::connect(&listen_url).await {
                Ok(l) => l,
                Err(e) => {
                    eprintln!(
                        "core: outbox listen connect failed ({})",
                        e.as_database_error().map_or("io", |_| "db")
                    );
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    continue;
                }
            };
            if listener.listen_all(LISTEN_CHANNELS).await.is_err() {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                continue;
            }
            eprintln!("core: listening on {EVENT_OUTBOX_CHANNEL} + {EVENT_OUTBOX_TS_CHANNEL}");
            loop {
                let n = match listener.recv().await {
                    Ok(n) => n,
                    Err(_) => break,
                };
                let id = n.payload();
                // TS 와 같은 꼴만(1~19자리 양수).
                if id.is_empty()
                    || id.len() > 19
                    || id.starts_with('0')
                    || !id.bytes().all(|b| b.is_ascii_digit())
                {
                    DROPPED.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                let row: Option<(String, f64)> = sqlx::query_as(
                    "select event::text, (extract(epoch from (clock_timestamp() - created_at)) * 1000)::float8 \
                     from event_outbox where id = $1::bigint",
                )
                .bind(id)
                .fetch_optional(&pool)
                .await
                .ok()
                .flatten();
                let Some((text, lag)) = row else {
                    DROPPED.fetch_add(1, Ordering::Relaxed);
                    continue;
                };
                match serde_json::from_str::<Value>(&text) {
                    Ok(mut v) if to_workspace_event(&v) => {
                        // 글 이벤트는 목록·읽기와 같은 서버 투영을 싣는다(R5 카드 B, Q4).
                        super::card_ui::attach_event(&mut v);
                        RECEIVED.fetch_add(1, Ordering::Relaxed);
                        LAST_LAG_MS.store(lag.max(0.0) as i64, Ordering::Relaxed);
                        hub.emit(v);
                    }
                    _ => {
                        DROPPED.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn visibility_follows_golden() {
        assert!(visible_to(
            &json!({ "type": "message.created", "audience": "all" }),
            "a"
        ));
        assert!(visible_to(
            &json!({ "type": "message.created", "audience": ["a"] }),
            "a"
        ));
        assert!(!visible_to(
            &json!({ "type": "message.created", "audience": ["b"] }),
            "a"
        ));
        assert!(visible_to(
            &json!({ "type": "inbox.updated", "accountId": "a" }),
            "a"
        ));
        assert!(!visible_to(
            &json!({ "type": "inbox.updated", "accountId": "b" }),
            "a"
        ));
        assert!(visible_to(
            &json!({ "type": "presence.changed", "accountId": "b" }),
            "a"
        ));
        assert!(
            !visible_to(&json!({ "type": "nope", "audience": "all" }), "a"),
            "모르는 종류는 아무에게도"
        );
    }

    #[test]
    fn listens_to_both_origins() {
        assert_eq!(
            LISTEN_CHANNELS,
            ["harkroom_event_outbox", "harkroom_event_outbox_ts"]
        );
    }

    /// outbox 에는 비밀값이 실리면 안 된다 — 보존이 5분이라도 표에 남는다. 비밀 계열 종류가 버스에 들어오면 여기서 빨개진다.
    #[test]
    fn no_secret_types_on_bus() {
        let t = tables();
        for ty in t.bus_all.iter().chain(t.visibility.keys()) {
            assert!(
                !ty.to_ascii_lowercase().contains("secret"),
                "secret 계열 이벤트 종류는 버스에 싣지 않는다: {ty}"
            );
        }
    }

    #[test]
    fn outbox_shape_follows_golden() {
        assert!(to_workspace_event(
            &json!({ "type": "agent_team.changed", "teamId": "t", "audience": "all" })
        ));
        assert!(
            !to_workspace_event(&json!({ "type": "agent_team.changed", "teamId": "t" })),
            "audience 없음"
        );
        assert!(
            !to_workspace_event(&json!({ "type": "inbox.updated" })),
            "accountId 없음"
        );
        assert!(!to_workspace_event(
            &json!({ "type": "typing.whatever", "audience": "all" })
        ));
        assert!(!to_workspace_event(&json!([1])));
    }
}
