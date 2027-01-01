//! 사용량 새로고침 — 사람이 누르면 붙어 있는 **본인의 다른 기기들**도 다시 재서 올린다.
//!
//! 흐름
//! - `POST /accounts/me/provider-usage/refresh` 는 사람의 로그인 세션만 받는다. 서버가 본인 기기를 고르고 이벤트(`usage.changed` 의
//!   `refresh`)로 알린다. 기기가 붙은 서버 프로세스가 주인·폐기·스위치·안내 확인을 **다시 확인하고** `usage.refresh` 를 보낸다.
//!   기기로 가는 것은 번호뿐이다.
//! - 기기는 다시 재고 그 번호를 실은 `usage.report` 로 답한다. 적은 뒤에 끝났다고 알린다.
//!
//! 끝나지 않은 채 남지 않는다
//! - 답이 없으면 [`WAIT_MS`] 뒤, 연결이 끊기면 곧바로 「응답 없음」이다. 상태를 바꾸는 타이머가 아니라 읽을 때 판정한다.
//! - 새로고침을 모르는 옛 오퍼레이터와 붙어 있지 않은 기기에는 보내지 않고 그 까닭을 곧바로 돌려준다.
//!
//! 상태는 메모리에만 있다(표가 없다). 이벤트가 모든 서버 프로세스에 가므로 어느 프로세스에 물어도 같다. 서버가 다시 뜨면 잊는다 —
//! 그러면 `refresh` 가 `null` 이고, 화면은 끝난 것으로 본다.
use super::*;

/// 한 기기에 다시 보내는 간격.
pub const COOLDOWN_MS: i64 = 30 * 1000;
/// 닿지 않은 기기를 다시 찾는 간격. 그동안의 누름은 앞 결과를 그대로 보여 주고 이벤트를 새로 쓰지 않는다.
pub const OFFLINE_COOLDOWN_MS: i64 = 5 * 1000;
/// 기기의 답을 기다리는 시간. 재는 데 45초까지, 앞 보고와의 간격에 10초까지, 다른 커뮤니티의 새로고침을 기다리는 데 30초까지 걸린다.
pub const WAIT_MS: i64 = 90 * 1000;
/// 끝난 결과를 보여 주는 시간.
const SHOW_MS: i64 = 10 * 60 * 1000;
/// 한 번에 고를 수 있는 기기 수.
const MAX_PICK: usize = 64;
/// `usage.report` 에서 답하는 번호가 실리는 칸.
pub const ANSWER: &str = "refreshed";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// 어느 서버에도 붙어 있지 않다.
    Offline,
    /// 새로고침을 모르는 옛 오퍼레이터다.
    Unsupported,
    Reading,
    Done,
    /// 그 기기의 설정 파일에서 껐다.
    Off,
    /// 답은 왔지만 적지 못했다.
    Failed,
}

impl Phase {
    fn word(self) -> &'static str {
        match self {
            Phase::Offline => "offline",
            Phase::Unsupported => "unsupported",
            Phase::Reading => "reading",
            Phase::Done => "done",
            Phase::Off => "off",
            Phase::Failed => "failed",
        }
    }
    fn from_word(s: &str) -> Option<Self> {
        [
            Phase::Offline,
            Phase::Unsupported,
            Phase::Reading,
            Phase::Done,
            Phase::Off,
            Phase::Failed,
        ]
        .into_iter()
        .find(|p| p.word() == s)
    }
    /// 기기에 실제로 보낸 것인가.
    fn sent(self) -> bool {
        !matches!(self, Phase::Offline | Phase::Unsupported)
    }
}

#[derive(Debug, Clone)]
struct Entry {
    owner: String,
    /// 번호이자 시작한 때(ms).
    n: i64,
    phase: Phase,
    /// 시작할 때 이 프로세스에 붙어 있었다 — 그때만 여기서 끊김을 알 수 있다.
    here: bool,
}

/// 기기마다 마지막 새로고침 하나.
#[derive(Clone, Default)]
pub struct Refreshes(Arc<Mutex<HashMap<String, Entry>>>);

impl Refreshes {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 시작한다. 재는 중이거나 [`COOLDOWN_MS`] 안에 보낸 기기, [`OFFLINE_COOLDOWN_MS`] 안에 찾아봤고
    /// 여전히 여기 붙어 있지 않은 기기는 앞 것을 그대로 둔다. 새로 시작한 기기만 돌려준다.
    fn begin(&self, owner: &str, picked: &[(String, Phase)], now: i64) -> Vec<(String, Phase)> {
        let mut m = self.lock();
        m.retain(|_, e| now - e.n < SHOW_MS);
        let mut fresh = vec![];
        for (id, phase) in picked {
            let busy = m.get(id).is_some_and(|e| {
                let age = now - e.n;
                e.owner == owner
                    && if e.phase.sent() {
                        age < COOLDOWN_MS
                            || (e.phase == Phase::Reading && phase.sent() && age < WAIT_MS)
                    } else {
                        *phase == Phase::Offline && age < OFFLINE_COOLDOWN_MS
                    }
            });
            if busy {
                continue;
            }
            m.insert(
                id.clone(),
                Entry {
                    owner: owner.to_owned(),
                    n: now,
                    phase: *phase,
                    here: *phase != Phase::Offline,
                },
            );
            fresh.push((id.clone(), *phase));
        }
        fresh
    }

    /// 알리지 못한 시작을 거둔다.
    fn cancel(&self, n: i64, ids: &[(String, Phase)]) {
        let mut m = self.lock();
        for (id, _) in ids {
            if m.get(id).is_some_and(|e| e.n == n) {
                m.remove(id);
            }
        }
    }

    /// 다른 프로세스가 시작한 것을 적는다. 이미 아는 번호거나 더 낡았으면 그대로 둔다.
    fn learn(&self, id: &str, owner: &str, n: i64, phase: Phase, here: bool) {
        let mut m = self.lock();
        m.retain(|_, e| n - e.n < SHOW_MS);
        if m.get(id).is_none_or(|e| e.n < n) {
            m.insert(
                id.to_owned(),
                Entry {
                    owner: owner.to_owned(),
                    n,
                    phase,
                    here,
                },
            );
        }
    }

    /// 그 번호의 상태를 바꾼다. 앞서 끝난 것은 바꾸지 않는다. 바뀌었으면 주인.
    fn settle(&self, id: &str, n: i64, phase: Phase) -> Option<String> {
        let mut m = self.lock();
        let e = m.get_mut(id).filter(|e| e.n == n)?;
        let open = matches!(e.phase, Phase::Reading | Phase::Offline);
        if !open || e.phase == phase {
            return None;
        }
        e.phase = phase;
        Some(e.owner.clone())
    }

    /// 그 기기의 새로고침. 없거나 오래됐거나 주인이 다르면 `null`.
    pub fn view(&self, id: &str, owner: &str, online: bool, now: i64) -> Value {
        let m = self.lock();
        let Some(e) = m
            .get(id)
            .filter(|e| e.owner == owner && now - e.n < SHOW_MS)
        else {
            return Value::Null;
        };
        let reading = e.phase == Phase::Reading;
        let state = if reading && (now - e.n >= WAIT_MS || (e.here && !online)) {
            "no_response"
        } else {
            e.phase.word()
        };
        let ends = (state == "reading").then_some(e.n + WAIT_MS);
        json!({ "state": state, "startedAt": iso(Some(e.n)), "endsAt": iso(ends) })
    }
}

/// 새로고침할 수 있는 기기 — 내 것이고 폐기되지 않았고 올리기가 켜져 있고 안내를 확인했고 내 구독 풀이 있다. 보내기 직전에도 이것으로
/// 다시 확인한다. `$2` 가 null 이면 모두.
const TARGETS_SQL: &str = "select o.id::text from operator o \
      where o.owner_account_id = $1::uuid and o.revoked_at is null and o.usage_upload \
        and ($2::text[] is null or o.id::text = any($2)) \
        and exists (select 1 from provider_usage_notice n where n.account_id = o.owner_account_id) \
        and exists (select 1 from credential_presence p join exec_credential c on c.id = p.credential_id \
                     where p.operator_id = o.id and c.kind = 'pool' and c.owner_account_id = o.owner_account_id) \
      order by o.created_at, o.id";

async fn targets(
    pool: &PgPool,
    owner: &str,
    ids: Option<&[String]>,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(TARGETS_SQL)
        .bind(owner)
        .bind(ids)
        .fetch_all(pool)
        .await
}

async fn publish(pool: &PgPool, event: &Value) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    emit_event(&mut tx, event).await?;
    tx.commit().await
}

fn state_event(id: &str, owner: &str, n: i64, phase: Phase) -> Value {
    json!({ "type": "usage.changed", "operatorId": id, "refresh": { "n": n, "state": phase.word() }, "audience": [owner] })
}

/// 상태를 바꾸고 다른 프로세스와 주인의 앱에 알린다.
async fn settle(core: &OperatorCore, id: &str, n: i64, phase: Phase) {
    let Some(owner) = core.usage_refresh.settle(id, n, phase) else {
        return;
    };
    if let Err(e) = publish(&core.write, &state_event(id, &owner, n, phase)).await {
        eprintln!(
            "core: usage refresh signal failed ({})",
            crate::db_trace::kind(&e)
        );
    }
}

/// 기기가 번호를 실어 답했고 그 보고를 다 처리했다. 묻지 않은 번호는 버린다.
pub(super) async fn answered(core: &OperatorCore, id: &str, n: i64, phase: Phase) {
    settle(core, id, n, phase).await;
}

/// 이벤트 하나를 본다 — 새로고침의 시작이면 여기 붙은 기기에 보내고, 상태 바뀜이면 적는다.
pub(super) async fn heard(core: &OperatorCore, e: &Value) {
    if e.get("type").and_then(Value::as_str) != Some("usage.changed") {
        return;
    }
    let (Some(r), Some(owner)) = (
        e.get("refresh"),
        e.pointer("/audience/0").and_then(Value::as_str),
    ) else {
        return;
    };
    let Some(n) = r.get("n").and_then(Value::as_i64) else {
        return;
    };
    if let Some(id) = e.get("operatorId").and_then(Value::as_str) {
        if let Some(p) = r
            .get("state")
            .and_then(Value::as_str)
            .and_then(Phase::from_word)
        {
            core.usage_refresh.settle(id, n, p);
        }
        return;
    }
    // 늦게 온 시작은 버린다 — 화면은 이미 「응답 없음」이다.
    if now_ms() - n >= WAIT_MS {
        return;
    }
    let list = |k: &str| -> Vec<String> {
        r.get(k)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    let (asked, offline) = (list("asked"), list("offline"));
    let mut here = vec![];
    for (ids, phase) in [(&asked, Phase::Reading), (&offline, Phase::Offline)] {
        for id in ids {
            let known = core.hub.refreshes_usage(id);
            core.usage_refresh
                .learn(id, owner, n, phase, known.is_some());
            if known.is_some() {
                here.push(id.clone());
            }
        }
    }
    if here.is_empty() {
        return;
    }
    let ok = match targets(&core.write, owner, Some(&here)).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!(
                "core: usage refresh check failed ({})",
                crate::db_trace::kind(&e)
            );
            return;
        }
    };
    for id in ok {
        let sent = core.hub.send_usage_refresh(&id, n);
        // 시작한 프로세스가 「붙어 있지 않다」고 본 기기가 여기 있었다.
        if offline.contains(&id) {
            let p = if sent {
                Phase::Reading
            } else {
                Phase::Unsupported
            };
            settle(core, &id, n, p).await;
        }
    }
}

/// `POST /accounts/me/provider-usage/refresh` — 본문은 없어도 되고, `{ "operatorIds": [...] }` 로 기기를 고를 수 있다(실패한 기기만 다시).
///
/// 답: `{ "started": n, "devices": [{ operatorId, state, startedAt, endsAt }], "now" }`. `started` 는 이번에 새로 보낸 기기 수다 — 0 이면
/// 모두 방금 읽었거나(30초) 재는 중이거나 닿지 않는다. 진행은 `GET /accounts/me/provider-usage` 의 기기마다의 `refresh` 로 본다.
/// 내 것이 아닌 id 는 없는 것과 같다 — 목록에서 빠진다.
pub async fn start(State(core): State<Arc<OperatorCore>>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let body = match read_body(&parts.headers, body).await {
        Ok(b) => b,
        Err(r) => return no_store(r),
    };
    let auth = parts.extensions.get::<Auth>().cloned().unwrap_or_default();
    let me = match person(&auth) {
        Ok(m) => m,
        Err(r) => return no_store(r),
    };
    let picked = match picked(&body) {
        Ok(p) => p,
        Err(()) => {
            return no_store(json_err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "operatorIds",
            ));
        }
    };
    let refuse = |code, why| no_store(json_err(StatusCode::CONFLICT, code, why));
    if !core.hub.usage_lane().is_open() {
        return refuse("usage_off", "AI usage is not turned on for this server");
    }
    match confirmed(&core.write, &me.id).await {
        Ok(true) => {}
        Ok(false) => return refuse("notice_required", "confirm the upload notice first"),
        Err(e) => return no_store(internal(e)),
    }
    let ids = match targets(&core.write, &me.id, picked.as_deref()).await {
        Ok(v) => v,
        Err(e) => return no_store(internal(e)),
    };
    let now = now_ms();
    let phases: Vec<(String, Phase)> = ids
        .iter()
        .map(|id| {
            let p = match core.hub.refreshes_usage(id) {
                Some(true) => Phase::Reading,
                Some(false) => Phase::Unsupported,
                None => Phase::Offline,
            };
            (id.clone(), p)
        })
        .collect();
    let fresh = core.usage_refresh.begin(&me.id, &phases, now);
    let of = |p: Phase| -> Vec<&str> {
        fresh
            .iter()
            .filter(|(_, x)| *x == p)
            .map(|(id, _)| id.as_str())
            .collect()
    };
    let (asked, offline) = (of(Phase::Reading), of(Phase::Offline));
    if !asked.is_empty() || !offline.is_empty() {
        let e = json!({ "type": "usage.changed", "refresh": { "n": now, "asked": asked, "offline": offline }, "audience": [me.id] });
        if let Err(e) = publish(&core.write, &e).await {
            core.usage_refresh.cancel(now, &fresh);
            return no_store(internal(e));
        }
    }
    let devices: Vec<Value> = ids
        .iter()
        .map(|id| {
            let mut v = core
                .usage_refresh
                .view(id, &me.id, core.hub.is_online(id), now);
            v["operatorId"] = json!(id);
            v
        })
        .collect();
    no_store(
        super::super::operator_rest::json_text(
            json!({ "started": asked.len(), "devices": devices, "now": iso_from_ms(now) })
                .to_string(),
        )
        .into_response(),
    )
}

/// 본문에서 고른 기기. 없으면 모두(`None`).
fn picked(body: &Body) -> Result<Option<Vec<String>>, ()> {
    let o = match body {
        Body::None => return Ok(None),
        Body::Json(Value::Object(o)) => o,
        _ => return Err(()),
    };
    let Some(v) = o.get("operatorIds") else {
        return Ok(None);
    };
    let list = v.as_array().filter(|l| l.len() <= MAX_PICK).ok_or(())?;
    list.iter()
        .map(|x| {
            x.as_str()
                .filter(|s| is_zod_uuid(s))
                .map(str::to_ascii_lowercase)
                .ok_or(())
        })
        .collect::<Result<_, _>>()
        .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: i64 = 1_800_000_000_000;

    fn one(p: Phase) -> Vec<(String, Phase)> {
        vec![("d".to_owned(), p)]
    }
    fn state(r: &Refreshes, online: bool, now: i64) -> Value {
        r.view("d", "me", online, now)["state"].clone()
    }

    #[test]
    fn a_silent_or_dropped_device_does_not_stay_reading() {
        let r = Refreshes::default();
        r.begin("me", &one(Phase::Reading), T);
        assert_eq!(state(&r, true, T + WAIT_MS - 1), "reading");
        assert_eq!(state(&r, true, T + WAIT_MS), "no_response");
        assert_eq!(state(&r, false, T + 1), "no_response");
        assert_eq!(r.view("d", "other", true, T), Value::Null);
        // 늦게라도 답이 오면 끝난 것이다. 끝난 뒤에는 바뀌지 않는다.
        assert_eq!(r.settle("d", T, Phase::Done).as_deref(), Some("me"));
        assert_eq!(state(&r, false, T + WAIT_MS), "done");
        assert_eq!(r.settle("d", T, Phase::Failed), None);
        assert_eq!(r.view("d", "me", true, T + SHOW_MS), Value::Null);
    }

    #[test]
    fn pressing_again_within_thirty_seconds_or_while_reading_joins() {
        let r = Refreshes::default();
        assert_eq!(r.begin("me", &one(Phase::Reading), T).len(), 1);
        assert!(r.begin("me", &one(Phase::Reading), T + 60_000).is_empty());
        assert_eq!(r.settle("d", T + 60_000, Phase::Done), None, "모르는 번호");
        r.settle("d", T, Phase::Done);
        assert!(
            r.begin("me", &one(Phase::Reading), T + COOLDOWN_MS - 1)
                .is_empty()
        );
        assert_eq!(
            r.begin("me", &one(Phase::Reading), T + COOLDOWN_MS).len(),
            1
        );
        // 닿지 않았던 기기가 붙었으면 기다리지 않고 다시 해 볼 수 있다.
        let r = Refreshes::default();
        r.begin("me", &one(Phase::Offline), T);
        assert_eq!(r.begin("me", &one(Phase::Reading), T + 1).len(), 1);
    }

    #[test]
    fn a_device_that_stays_offline_is_looked_for_again_after_a_short_gap() {
        for was in [Phase::Offline, Phase::Unsupported] {
            let r = Refreshes::default();
            let off = one(Phase::Offline);
            assert_eq!(r.begin("me", &off, T).len(), 1);
            r.settle("d", T, was);
            let early = T + OFFLINE_COOLDOWN_MS - 1;
            assert!(r.begin("me", &off, early).is_empty());
            assert_eq!(state(&r, false, early), was.word(), "앞 결과를 보여 준다");
            // 막힌 누름은 간격을 늘리지 않는다.
            assert_eq!(r.begin("me", &off, T + OFFLINE_COOLDOWN_MS).len(), 1);
        }
    }

    #[test]
    fn a_device_on_another_process_is_not_called_dropped_here() {
        let r = Refreshes::default();
        r.learn("d", "me", T, Phase::Offline, false);
        r.settle("d", T, Phase::Reading);
        assert_eq!(state(&r, false, T + 1), "reading");
        r.learn("d", "me", T - 5, Phase::Offline, false);
        assert_eq!(state(&r, false, T + 1), "reading", "낡은 시작은 버린다");
    }
}
