//! P2(s47) — 단계 고르기(`HARKROOM_CRED_TIER=on`)가 고른 턴의 **스레드 줄**: 선호 빗나감 ↪ · 선호로 돌아옴 ↩ ·
//! 단계 넘어감 ⤵ · 첫 단계로 돌아옴 ⤴ (시안 v3 harkroom://message/5deacf38-54d7-4ddb-895a-779f3e3dd5ad, D6·D9).
//!
//! **바뀔 때만 한 줄**이다 — 같은 (에이전트, 스레드)의 바로 앞 임대(자격 줄·하네스·그 줄의 단계)와 견준다([`route_of`], 순수).
//! 상태를 따로 적지 않는다: 앞 임대가 곧 「지난번 어디로 돌았나」다.
//! - ↪ 선호를 못 써 다른 줄로 돈다: 앞 임대가 없거나, 앞 임대가 선호대로 돌았거나, 앞 임대와 줄·하네스가 다를 때.
//! - ↩ 선호로 돈다: 앞 임대가 선호대로 돌지 않았을 때.
//! - ⤵ 첫 단계가 아닌 단계로 돈다(선호 없음): 앞 임대의 단계가 지금과 다를 때.
//! - ⤴ 첫 단계로 돈다(선호 없음): 앞 임대가 뒤 단계였을 때.
//!
//! 싣는 것: 에이전트 계정 id·핸들 · 자격 이름과 종류 · 하네스 이름 · 단계 번호 · 까닭 꼬리표. 자격 줄 id·비밀·주소·기기는 싣지 않는다.
//! 줄을 못 올려도 턴의 답은 바뀌지 않는다(흔적만).
use super::cred_limit::Limit;
use super::cred_line::{LINE_KEY_PREFIX, plain_label};
use super::cred_tier::{Miss, Pref, PrefOut, Tier, TierRow};
use super::lease_pick::Turn;
use super::run_pick::Kind;

/// 줄 meta 의 종류.
pub const LINE_KIND: &str = "cred.route";

/// 이 턴이 고른 것(임대 발급 tx 안에서 만든다).
#[derive(Debug, Clone, PartialEq)]
pub struct Now {
    pub cred: String,
    pub harness: String,
    pub tier: i16,
    pub first_tier: i16,
    pub pref: Pref,
    pub out: PrefOut,
    /// 첫 단계의 첫 줄에 살아 있는 한도 표지(⤵ 까닭).
    pub lead_limit: Option<Limit>,
    /// 비켜 간 줄이 쓸 수 없는 모델 — 선호한 줄의 것([`Miss::Model`]), 아니면 첫 단계의 첫 안 맞는 줄의 것.
    /// 빈 글자면 모델을 아직 고르지 않은 줄이다([`super::model_pair::From::Missing`]).
    pub model: Option<String>,
    /// 선호 종류의 줄 id 들 — 앞 임대가 그 종류로 돌았는지 본다.
    pub of_kind: Vec<String>,
}

/// 바로 앞 임대.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prev {
    pub cred: Option<String>,
    pub harness: Option<String>,
    pub tier: Option<i16>,
}

/// 남길 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    PrefMiss {
        miss: Miss,
        pref: Pref,
        to: String,
        harness: String,
        /// [`Miss::Model`] 일 때 그 모델.
        model: Option<String>,
    },
    PrefBack {
        to: String,
        harness: String,
    },
    Down {
        from_tier: i16,
        to_tier: i16,
        to: String,
        reason: Limit,
        /// 있으면 까닭은 한도가 아니라 모델이다.
        model: Option<String>,
    },
    Up {
        to_tier: i16,
        to: String,
    },
    /// 턴에 지정한 줄(`from`)을 못 써서 다른 줄로 돈다. 지정은 한 번이라 앞 임대와 견주지 않고 늘 적는다.
    TurnMiss {
        miss: Miss,
        from: Option<String>,
        to: String,
        model: Option<String>,
    },
    /// 선호 종류를 못 써서 다른 줄로 돈다.
    KindMiss {
        miss: Miss,
        kind: Kind,
        to: String,
        model: Option<String>,
    },
}

impl Route {
    pub fn tag(&self) -> &'static str {
        match self {
            Route::PrefMiss { .. } => "pref_miss",
            Route::PrefBack { .. } => "pref_back",
            Route::Down { .. } => "tier_down",
            Route::Up { .. } => "tier_up",
            Route::TurnMiss { .. } => "turn_miss",
            Route::KindMiss { .. } => "kind_miss",
        }
    }

    /// 턴이 일을 시작하기 전에 서야 하는 줄인가 — 지정한 연결·선호 종류를 비켜 갔다.
    pub fn before_start(&self) -> bool {
        matches!(self, Route::TurnMiss { .. } | Route::KindMiss { .. })
    }
}

/// 고른 결과 → [`Now`](순수). 고른 줄이 없으면(기다림·다 못 씀) `None`.
pub fn now_of(rows: &[TierRow], tier: &Tier, pref: &Pref, out: PrefOut) -> Option<Now> {
    let Tier::Use {
        index,
        chosen,
        harness,
        ..
    } = tier
    else {
        return None;
    };
    // 선호 종류로 골랐으면 그 종류의 줄만 놓고 단계를 센다 — 비켜 간 것이 아니라 보지 않은 단계다.
    let seen = |r: &&TierRow| out != PrefOut::KindHit || Kind::of(r) == pref.kind;
    let first_tier = rows.iter().filter(seen).map(|r| r.tier).min()?;
    let by_pref = out == PrefOut::Miss(Miss::Model);
    let turn = pref.turn.as_ref().and_then(|t| t.credential_id.as_ref());
    let passed = |r: &&TierRow| match out {
        PrefOut::TurnMiss(_) => r.row.id.as_ref() == turn,
        PrefOut::KindMiss(_) => Kind::of(r) == pref.kind,
        _ => seen(r) && passed_tier(r, by_pref, pref, first_tier),
    };
    Some(Now {
        cred: chosen.id()?.to_owned(),
        harness: harness.clone(),
        tier: rows.get(*index)?.tier,
        first_tier,
        pref: pref.clone(),
        out,
        lead_limit: rows
            .iter()
            .filter(seen)
            .filter(|r| r.tier == first_tier)
            .find_map(|r| r.limited_here),
        model: rows
            .iter()
            .filter(passed)
            .find_map(|r| r.misfit.as_ref().map(|m| m.model.clone())),
        of_kind: rows
            .iter()
            .filter(|r| pref.kind.is_some() && Kind::of(r) == pref.kind)
            .filter_map(|r| r.row.id.clone())
            .collect(),
    })
}

fn passed_tier(r: &TierRow, by_pref: bool, pref: &Pref, first_tier: i16) -> bool {
    match (by_pref, &pref.credential_id, &pref.harness) {
        (true, Some(id), _) => r.row.id.as_ref() == Some(id),
        (true, None, Some(h)) => r.row.harness == *h,
        _ => r.tier == first_tier,
    }
}

fn on_pref(p: &Prev, pref: &Pref) -> bool {
    pref.credential_id
        .as_deref()
        .is_none_or(|c| p.cred.as_deref() == Some(c))
        && pref
            .harness
            .as_deref()
            .is_none_or(|h| p.harness.as_deref() == Some(h))
}

fn on_kind(p: &Prev, now: &Now) -> bool {
    p.cred.as_ref().is_some_and(|c| now.of_kind.contains(c))
}

/// 바뀔 때만 줄(순수, D6·D9).
pub fn route_of(now: &Now, prev: Option<&Prev>) -> Option<Route> {
    match now.out {
        PrefOut::Miss(miss) => {
            let changed = match prev {
                None => true,
                Some(p) => {
                    on_pref(p, &now.pref)
                        || p.cred.as_deref() != Some(now.cred.as_str())
                        || p.harness.as_deref().is_some_and(|h| h != now.harness)
                }
            };
            changed.then(|| Route::PrefMiss {
                miss,
                pref: now.pref.clone(),
                to: now.cred.clone(),
                harness: now.harness.clone(),
                model: now.model.clone().filter(|_| miss == Miss::Model),
            })
        }
        PrefOut::TurnHit => None,
        PrefOut::TurnMiss(miss) => Some(Route::TurnMiss {
            miss,
            from: now.pref.turn.as_ref().and_then(|t| t.credential_id.clone()),
            to: now.cred.clone(),
            model: now.model.clone().filter(|_| miss == Miss::Model),
        }),
        PrefOut::KindMiss(miss) => {
            let kind = now.pref.kind?;
            let changed = prev
                .is_none_or(|p| on_kind(p, now) || p.cred.as_deref() != Some(now.cred.as_str()));
            changed.then(|| Route::KindMiss {
                miss,
                kind,
                to: now.cred.clone(),
                model: now.model.clone().filter(|_| miss == Miss::Model),
            })
        }
        PrefOut::KindHit if prev.is_some_and(|p| !on_kind(p, now)) => Some(Route::PrefBack {
            to: now.cred.clone(),
            harness: now.harness.clone(),
        }),
        PrefOut::Hit if prev.is_some_and(|p| !on_pref(p, &now.pref)) => Some(Route::PrefBack {
            to: now.cred.clone(),
            harness: now.harness.clone(),
        }),
        // 자격 선호로 고른 줄은 단계를 건너뛴 것이라 넘김이 아니다. 하네스 선호는 `T*` 안에서만 고르므로(security ①)
        // 그 단계가 뒤 단계면 단계 넘어감·돌아옴 줄은 선호가 없을 때와 같다.
        PrefOut::Hit if now.pref.credential_id.is_some() => None,
        PrefOut::Hit | PrefOut::Unset | PrefOut::KindHit => {
            let prev_tier = prev.and_then(|p| p.tier);
            if now.tier > now.first_tier && prev_tier != Some(now.tier) {
                Some(Route::Down {
                    from_tier: now.first_tier,
                    to_tier: now.tier,
                    to: now.cred.clone(),
                    reason: now.lead_limit.unwrap_or(Limit::Quota),
                    // 첫 단계에 한도에 걸린 줄이 있으면 전처럼 한도를 적는다.
                    model: now.model.clone().filter(|_| now.lead_limit.is_none()),
                })
            } else if now.tier == now.first_tier && prev_tier.is_some_and(|t| t > now.first_tier) {
                Some(Route::Up {
                    to_tier: now.tier,
                    to: now.cred.clone(),
                })
            } else {
                None
            }
        }
    }
}

/// 바로 앞 임대 — 하네스 칸(migration 245)은 하네스 집합 판에서만 읽는다(권한이 그 판에만 있다).
pub const PREV_SQL: &str = "select s.credential_id::text, null::text, \
       (select x.tier from agent_exec_credential x where x.agent_id = s.agent_id and x.credential_id = s.credential_id) \
     from secret_turn_lease s \
    where s.agent_id = $1::uuid and s.thread_root_id = $2::uuid and s.id <> $3::uuid and s.credential_id is not null \
    order by s.created_at desc limit 1";

pub const PREV_SQL_HARNESS: &str = "select s.credential_id::text, s.harness, \
       (select x.tier from agent_exec_credential x where x.agent_id = s.agent_id and x.credential_id = s.credential_id) \
     from secret_turn_lease s \
    where s.agent_id = $1::uuid and s.thread_root_id = $2::uuid and s.id <> $3::uuid and s.credential_id is not null \
    order by s.created_at desc limit 1";

pub async fn prev_on(conn: &mut sqlx::PgConnection, t: &Turn<'_>) -> sqlx::Result<Option<Prev>> {
    let multi = super::cred_tier::multi_of(
        super::cred_tier::mode(),
        super::cred_tier::harness_pick_enabled(),
    );
    let row: Option<(Option<String>, Option<String>, Option<i16>)> =
        sqlx::query_as(if multi { PREV_SQL_HARNESS } else { PREV_SQL })
            .bind(t.agent_id)
            .bind(t.thread_root_id)
            .bind(t.lease_id)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(row.map(|(cred, harness, tier)| Prev {
        cred,
        harness,
        tier,
    }))
}

/// 멱등 열쇠 — 같은 임대의 같은 갈래는 한 줄. 서버만 쓰는 머리([`LINE_KEY_PREFIX`])를 쓴다.
pub fn line_key(lease_id: &str, route: &Route) -> String {
    format!("{LINE_KEY_PREFIX}route:{lease_id}:{}", route.tag())
}

fn miss_why(m: Miss) -> &'static str {
    match m {
        Miss::Model => "선호한 연결이 고른 모델을 쓸 수 없음",
        Miss::NotListed => "선호한 연결이 목록에 없음",
        Miss::NoHarness => "선호한 AI 도구를 쓸 수 없음",
        Miss::Limited => "선호한 연결이 한도 소진·로그인 끊김",
        Miss::NotHere => "이 기기에서 쓸 수 없음",
        Miss::Busy => "선호한 연결이 바쁨",
    }
}

/// 턴 지정·선호 종류를 비켜 간 까닭. 빈 모델은 아직 고르지 않은 것이다.
fn passed_why(m: Miss, model: Option<&str>) -> String {
    match model.map(plain_label).as_deref() {
        Some("") => "쓸 모델을 아직 고르지 않음".to_owned(),
        Some(m) => format!("{m} 모델을 쓸 수 없음"),
        None => super::run_pick::why(m).to_owned(),
    }
}

fn put_model(detail: &mut serde_json::Value, model: Option<&str>) {
    if let Some(m) = model.map(plain_label).filter(|m| !m.is_empty()) {
        detail["model"] = serde_json::json!(m);
    }
}

/// 구독과 API 키 사이를 넘었으면 (앞, 뒤) 종류(순수). 한쪽을 모르면(지워진 연결) `None`.
fn crossed(from: Option<Kind>, to_line: &str) -> Option<(Kind, Kind)> {
    let to = Kind::of_line(Some(to_line))?;
    from.filter(|f| *f != to).map(|f| (f, to))
}

/// 종류를 넘었다는 말 — 본문 끝에 붙인다. 앱이 제 언어로 그릴 재료는 `crossed` 칸이다.
fn put_crossed(detail: &mut serde_json::Value, crossed: Option<(Kind, Kind)>) -> String {
    let Some((from, to)) = crossed else {
        return String::new();
    };
    detail["crossed"] = serde_json::json!({ "from": from.tag(), "to": to.tag() });
    match to {
        Kind::ApiKey => " · 구독에서 API 키로 넘어감",
        Kind::Subscription => " · API 키에서 구독으로 넘어감",
    }
    .to_owned()
}

/// 줄의 본문과 meta(순수). `name` 은 자격 줄 id → (이름, 종류).
pub fn route_line(
    agent: &str,
    handle: &str,
    route: &Route,
    name: &dyn Fn(&str) -> Option<(String, String)>,
) -> Option<(String, serde_json::Map<String, serde_json::Value>)> {
    use serde_json::json;
    let who = plain_label(handle);
    let label = |id: &str| name(id).map(|(n, k)| (plain_label(&n), k));
    let (body, detail, key) = match route {
        Route::PrefMiss {
            miss,
            pref,
            to,
            harness,
            model,
        } => {
            let (to_name, to_kind) = label(to)?;
            let pref_name = pref
                .credential_id
                .as_deref()
                .map(|id| label(id).map_or_else(|| "?".to_owned(), |(n, _)| n));
            // 하네스 이름은 본문에 적지 않는다(meta 에만). 연결 없이 하네스만 있거나 연결은 같고 하네스만 바뀌었으면
            // 모델을 고를 때 함께 저장된 것이라 「고른 모델」로 부른다 — 앱의 `credRoute.prefUnnamed` 와 같은 말이다.
            let pref_txt = match &pref_name {
                Some(n) if pref.harness.is_none() || *n != to_name => n.as_str(),
                _ => "고른 모델",
            };
            let model = model.as_deref().map(plain_label);
            let why = match model.as_deref() {
                Some("") => "선호한 연결의 모델을 아직 고르지 않음".to_owned(),
                Some(m) => format!("선호한 연결은 {m} 모델을 쓸 수 없음"),
                None => miss_why(*miss).to_owned(),
            };
            let mut detail = json!({ "miss": miss.tag(), "pref": { "name": pref_name, "harness": pref.harness },
                        "to": { "name": to_name, "kind": to_kind, "harness": harness } });
            if let Some(m) = model.filter(|m| !m.is_empty()) {
                detail["model"] = json!(m);
            }
            (
                format!("↪ {who}: 선호({pref_txt}) 대신 「{to_name}」(으)로 돎 — 까닭: {why}"),
                detail,
                "system.credRoute.prefMiss",
            )
        }
        Route::PrefBack { to, harness } => {
            let (to_name, to_kind) = label(to)?;
            (
                format!("↩ {who}: 선호한 「{to_name}」(으)로 돌아옴"),
                json!({ "to": { "name": to_name, "kind": to_kind, "harness": harness } }),
                "system.credRoute.prefBack",
            )
        }
        Route::Down {
            from_tier,
            to_tier,
            to,
            reason,
            model,
        } => {
            let (to_name, to_kind) = label(to)?;
            let model = model.as_deref().map(plain_label);
            let why = match (model.as_deref(), reason) {
                (Some(""), _) => format!(
                    "{from_tier}단계에 지금 쓸 수 있는 연결이 없음(모델을 고르지 않은 연결이 있음)"
                ),
                // 그 단계에 다른 까닭으로 못 쓰는 줄이 섞여 있어도 맞는 말이어야 한다 — 「모두」라고 하지 않는다.
                (Some(m), _) => {
                    format!("{from_tier}단계에 지금 {m} 모델로 돌 수 있는 연결이 없음")
                }
                (None, Limit::Quota) => {
                    format!(
                        "{from_tier}단계에 지금 쓸 수 있는 연결이 없음(사용 한도 소진·로그인 끊김)"
                    )
                }
                (None, Limit::Unreachable) => {
                    format!("{from_tier}단계에 지금 쓸 수 있는 연결이 없음(모델 서버에 닿지 못함)")
                }
            };
            let tag = model.as_ref().map_or(reason.tag(), |_| Miss::Model.tag());
            let mut detail = json!({ "fromTier": from_tier, "toTier": to_tier, "reason": tag,
                        "to": { "name": to_name, "kind": to_kind } });
            if let Some(m) = model.filter(|m| !m.is_empty()) {
                detail["model"] = json!(m);
            }
            (
                format!(
                    "⤵ {who}: {from_tier}단계 대신 {to_tier}단계 · 「{to_name}」(으)로 돎 — 까닭: {why}"
                ),
                detail,
                "system.credRoute.tierDown",
            )
        }
        Route::Up { to_tier, to } => {
            let (to_name, to_kind) = label(to)?;
            (
                format!("⤴ {who}: 다시 {to_tier}단계 · 「{to_name}」(으)로 돌아옴"),
                json!({ "toTier": to_tier, "to": { "name": to_name, "kind": to_kind } }),
                "system.credRoute.tierUp",
            )
        }
        Route::TurnMiss {
            miss,
            from,
            to,
            model,
        } => {
            let (to_name, to_kind) = label(to)?;
            let (from_name, from_kind) = from.as_deref().and_then(label).unzip();
            let why = passed_why(*miss, model.as_deref());
            let mut detail = json!({ "miss": miss.tag(), "from": { "name": from_name },
                        "to": { "name": to_name, "kind": to_kind } });
            put_model(&mut detail, model.as_deref());
            let from_kind = Kind::of_line(from_kind.as_deref());
            let over = put_crossed(&mut detail, crossed(from_kind, &to_kind));
            let from_txt =
                from_name.map_or_else(|| "지정한 연결".to_owned(), |n| format!("「{n}」"));
            (
                format!(
                    "↪ {who}: 이 턴에 지정한 {from_txt} 대신 「{to_name}」(으)로 돎 — 까닭: {why}{over}"
                ),
                detail,
                "system.credRoute.turnMiss",
            )
        }
        Route::KindMiss {
            miss,
            kind,
            to,
            model,
        } => {
            let (to_name, to_kind) = label(to)?;
            let why = passed_why(*miss, model.as_deref());
            let mut detail = json!({ "miss": miss.tag(), "prefKind": kind.tag(),
                        "to": { "name": to_name, "kind": to_kind } });
            put_model(&mut detail, model.as_deref());
            let over = put_crossed(&mut detail, crossed(Some(*kind), &to_kind));
            (
                format!(
                    "↪ {who}: 선호하는 {} 대신 「{to_name}」(으)로 돎 — 까닭: {why}{over}",
                    kind.label()
                ),
                detail,
                "system.credRoute.kindMiss",
            )
        }
    };
    let mut meta = serde_json::Map::new();
    meta.insert("accountId".into(), json!(agent));
    let mut d = detail;
    d["kind"] = json!(LINE_KIND);
    d["route"] = json!(route.tag());
    d["agentId"] = json!(agent);
    meta.insert("credRoute".into(), d);
    meta.insert(
        "i18n".into(),
        json!({ "key": key, "args": { "agentId": agent } }),
    );
    Some((body, meta))
}

const NAMES_SQL: &str =
    "select c.id::text, c.name, c.kind from exec_credential c where c.id = any($1::uuid[])";

/// 줄을 올린다(커밋 뒤, 요청 밖). 실패는 로그 한 줄.
pub async fn announce(agent_id: &str, lease_id: &str, channel: &str, root: &str, route: &Route) {
    let Some(post) = super::cred_line::line_post() else {
        eprintln!("front: credential route line off — no thread line");
        return;
    };
    match announce_on(post, agent_id, lease_id, channel, root, route).await {
        Ok(true) => {}
        Ok(false) => eprintln!("front: credential route line not posted"),
        Err(e) => eprintln!(
            "front: credential route line failed ({})",
            crate::db_trace::kind(&e)
        ),
    }
}

pub async fn announce_on(
    post: &super::msg_post::PostState,
    agent_id: &str,
    lease_id: &str,
    channel: &str,
    root: &str,
    route: &Route,
) -> sqlx::Result<bool> {
    use super::msg_post::{Origin, Outcome, PostBody, channel_is_dm, post_in_tx};
    let mut ids: Vec<String> = Vec::new();
    match route {
        Route::PrefMiss { pref, to, .. } => {
            ids.push(to.clone());
            ids.extend(pref.credential_id.clone());
        }
        Route::PrefBack { to, .. } | Route::Down { to, .. } | Route::Up { to, .. } => {
            ids.push(to.clone())
        }
        Route::TurnMiss { from, to, .. } => {
            ids.push(to.clone());
            ids.extend(from.clone());
        }
        Route::KindMiss { to, .. } => ids.push(to.clone()),
    }
    let rows: Vec<(String, String, String)> = sqlx::query_as(NAMES_SQL)
        .bind(&ids)
        .fetch_all(&post.write)
        .await?;
    let name = |id: &str| {
        rows.iter()
            .find(|(i, _, _)| i == id)
            .map(|(_, n, k)| (n.clone(), k.clone()))
    };
    let handle: Option<String> = sqlx::query_scalar(super::cred_line::HANDLE_SQL)
        .bind(agent_id)
        .fetch_optional(&post.write)
        .await?;
    let Some((body, meta)) = route_line(agent_id, handle.as_deref().unwrap_or(""), route, &name)
    else {
        return Ok(false);
    };
    let audience = super::audience::audience_for(&post.write, channel)
        .await?
        .to_json();
    let is_dm = channel_is_dm(&post.write, channel).await?;
    let input = PostBody {
        body,
        attachment_ids: Vec::new(),
        thread_root: Some(root.to_owned()),
        also_in_channel: false,
    };
    let origin = Origin {
        ui: None,
        meta,
        system: true,
        server_notice: true,
        no_mentions: true,
        ..Origin::default()
    };
    let key = line_key(lease_id, route);
    let out = post_in_tx(
        post,
        channel,
        agent_id,
        true,
        &input,
        Some(&key),
        &audience,
        is_dm,
        &origin,
    )
    .await?;
    Ok(matches!(out, Outcome::Posted { .. } | Outcome::Replayed(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now(out: PrefOut, tier: i16, pref: Pref) -> Now {
        Now {
            cred: "b".into(),
            harness: "claude-code".into(),
            tier,
            first_tier: 1,
            pref,
            out,
            lead_limit: Some(Limit::Quota),
            model: None,
            of_kind: Vec::new(),
        }
    }
    #[test]
    fn a_missed_turn_pick_is_told_every_time_and_a_missed_kind_once() {
        let p = Pref {
            turn: Some(crate::core::run_pick::TurnPick {
                credential_id: Some("a".into()),
                required: false,
                by_owner: false,
            }),
            ..Pref::default()
        };
        let n = now(PrefOut::TurnMiss(Miss::Limited), 1, p);
        for before in [None, Some(prev("a", 1)), Some(prev("b", 1))] {
            let r = route_of(&n, before.as_ref()).expect("told");
            assert_eq!(r.tag(), "turn_miss");
        }
        let kind = Pref {
            kind: Some(Kind::ApiKey),
            ..Pref::default()
        };
        let mut n = now(PrefOut::KindMiss(Miss::Limited), 1, kind.clone());
        n.of_kind = vec!["k".into()];
        let tag = |p: Option<Prev>, n: &Now| route_of(n, p.as_ref()).map(|r| r.tag());
        assert_eq!(tag(None, &n), Some("kind_miss"));
        assert_eq!(tag(Some(prev("k", 1)), &n), Some("kind_miss"));
        assert_eq!(tag(Some(prev("b", 1)), &n), None, "바뀔 때만");
        let mut back = now(PrefOut::KindHit, 1, kind);
        back.cred = "k".into();
        back.of_kind = vec!["k".into()];
        assert_eq!(tag(Some(prev("b", 1)), &back), Some("pref_back"));
        assert_eq!(tag(Some(prev("k", 1)), &back), None);
    }

    #[test]
    fn a_missed_pick_says_when_it_crossed_between_subscription_and_key() {
        let name = |id: &str| match id {
            "sub" | "sub2" => Some((id.to_owned(), "pool".to_owned())),
            "key" => Some((id.to_owned(), "key".to_owned())),
            _ => None,
        };
        let turn = |from: &str, to: &str| {
            let r = Route::TurnMiss {
                miss: Miss::Limited,
                from: Some(from.into()),
                to: to.into(),
                model: None,
            };
            assert!(r.before_start());
            route_line("a", "bot", &r, &name).unwrap()
        };
        let (body, meta) = turn("sub", "key");
        assert!(body.ends_with(" · 구독에서 API 키로 넘어감"), "{body}");
        assert_eq!(
            meta["credRoute"]["crossed"],
            serde_json::json!({ "from": "subscription", "to": "api_key" })
        );
        assert!(
            turn("key", "sub")
                .0
                .ends_with(" · API 키에서 구독으로 넘어감")
        );
        // 같은 종류이거나 지정한 연결이 지워져 종류를 모르면 적지 않는다.
        for from in ["sub2", "gone"] {
            let (body, meta) = turn(from, "sub");
            assert!(!body.contains("넘어감"), "{body}");
            assert!(meta["credRoute"].get("crossed").is_none());
        }
        let r = Route::KindMiss {
            miss: Miss::NotListed,
            kind: Kind::ApiKey,
            to: "sub".into(),
            model: None,
        };
        assert!(r.before_start());
        assert!(
            route_line("a", "bot", &r, &name)
                .unwrap()
                .0
                .ends_with(" · API 키에서 구독으로 넘어감")
        );
    }

    fn prev(cred: &str, tier: i16) -> Prev {
        Prev {
            cred: Some(cred.into()),
            harness: None,
            tier: Some(tier),
        }
    }
    fn pref_a() -> Pref {
        Pref {
            credential_id: Some("a".into()),
            harness: None,
            ..Pref::default()
        }
    }

    #[test]
    fn pref_miss_line_only_when_route_changes() {
        let n = now(PrefOut::Miss(Miss::Limited), 2, pref_a());
        assert_eq!(
            route_of(&n, None).map(|r| r.tag()),
            Some("pref_miss"),
            "처음"
        );
        assert_eq!(
            route_of(&n, Some(&prev("a", 1))).map(|r| r.tag()),
            Some("pref_miss"),
            "앞 턴이 선호대로 돌았으면 빗나감의 시작"
        );
        assert_eq!(
            route_of(&n, Some(&prev("b", 2))),
            None,
            "같은 빗나감은 한 줄"
        );
        assert_eq!(
            route_of(&n, Some(&prev("c", 2))).map(|r| r.tag()),
            Some("pref_miss"),
            "다른 줄로 바뀌면 다시"
        );
    }

    #[test]
    fn pref_back_line_when_returning_to_preference() {
        let mut n = now(PrefOut::Hit, 2, pref_a());
        n.cred = "a".into();
        assert_eq!(route_of(&n, None), None, "앞 턴 없음 — 그냥 선호");
        assert_eq!(route_of(&n, Some(&prev("a", 2))), None, "계속 선호");
        assert_eq!(
            route_of(&n, Some(&prev("b", 1))).map(|r| r.tag()),
            Some("pref_back")
        );
    }

    #[test]
    fn harness_hit_in_a_later_tier_is_still_a_tier_line() {
        // 하네스 선호는 T* 안에서만 고른다 — 뒤 단계에서 그 하네스로 돌면 단계 넘어감 줄(선호 줄 아님).
        let h = Pref {
            credential_id: None,
            harness: Some("claude-code".into()),
            ..Pref::default()
        };
        let mut down = now(PrefOut::Hit, 2, h.clone());
        down.cred = "b".into();
        let mut p = prev("x", 1);
        p.harness = Some("claude-code".into());
        assert_eq!(
            route_of(&down, Some(&p)).map(|r| r.tag()),
            Some("tier_down")
        );
        // 자격 선호로 고른 뒤 단계 줄은 넘김이 아니다.
        let mut cred = now(PrefOut::Hit, 2, pref_a());
        cred.cred = "a".into();
        assert_eq!(route_of(&cred, Some(&prev("a", 2))), None);
        assert_eq!(route_of(&cred, None), None);
    }

    #[test]
    fn tier_lines_down_once_and_up_on_return() {
        let down = now(PrefOut::Unset, 2, Pref::default());
        assert_eq!(route_of(&down, None).map(|r| r.tag()), Some("tier_down"));
        assert_eq!(
            route_of(&down, Some(&prev("x", 1))).map(|r| r.tag()),
            Some("tier_down")
        );
        assert_eq!(
            route_of(&down, Some(&prev("b", 2))),
            None,
            "같은 단계는 한 줄"
        );
        let up = now(PrefOut::Unset, 1, Pref::default());
        assert_eq!(
            route_of(&up, Some(&prev("b", 2))).map(|r| r.tag()),
            Some("tier_up")
        );
        assert_eq!(route_of(&up, Some(&prev("b", 1))), None);
        assert_eq!(route_of(&up, None), None, "처음부터 1단계면 줄 없음");
    }

    #[test]
    fn lines_carry_names_not_ids_and_strip_mentions() {
        let name = |id: &str| match id {
            "a" => Some(("내 @풀".to_owned(), "pool".to_owned())),
            "b" => Some(("api key".to_owned(), "key".to_owned())),
            _ => None,
        };
        let r = Route::PrefMiss {
            miss: Miss::Busy,
            pref: Pref {
                credential_id: Some("a".into()),
                harness: Some("codex".into()),
                ..Pref::default()
            },
            to: "b".into(),
            harness: "claude-code".into(),
            model: None,
        };
        let (body, meta) = route_line("agent-1", "bot", &r, &name).unwrap();
        assert_eq!(
            body,
            "↪ bot: 선호(내 ＠풀) 대신 「api key」(으)로 돎 — 까닭: 선호한 연결이 바쁨"
        );
        // 하네스만 있는 선호와 같은 연결에서 하네스만 바뀐 때는 「고른 모델」이다.
        for id in [None, Some("b".to_owned())] {
            let r = Route::PrefMiss {
                miss: Miss::NoHarness,
                pref: Pref {
                    credential_id: id,
                    harness: Some("codex".into()),
                    ..Pref::default()
                },
                to: "b".into(),
                harness: "claude-code".into(),
                model: None,
            };
            assert_eq!(
                route_line("agent-1", "bot", &r, &name).unwrap().0,
                "↪ bot: 선호(고른 모델) 대신 「api key」(으)로 돎 — 까닭: 선호한 AI 도구를 쓸 수 없음"
            );
        }
        assert!(!body.contains("agent-1"));
        assert_eq!(meta["credRoute"]["route"], "pref_miss");
        assert_eq!(meta["credRoute"]["miss"], "busy");
        let d = Route::Down {
            from_tier: 1,
            to_tier: 2,
            to: "b".into(),
            reason: Limit::Quota,
            model: None,
        };
        assert_eq!(
            route_line("agent-1", "bot", &d, &name).unwrap().0,
            "⤵ bot: 1단계 대신 2단계 · 「api key」(으)로 돎 — 까닭: 1단계에 지금 쓸 수 있는 연결이 없음(사용 한도 소진·로그인 끊김)"
        );
        // 모델이 안 맞아 비켜 갔으면 한도가 아니라 모델을 적는다.
        let m = Route::Down {
            from_tier: 1,
            to_tier: 2,
            to: "b".into(),
            reason: Limit::Quota,
            model: Some("glm-4.6".into()),
        };
        let (body, meta) = route_line("agent-1", "bot", &m, &name).unwrap();
        assert_eq!(
            body,
            "⤵ bot: 1단계 대신 2단계 · 「api key」(으)로 돎 — 까닭: 1단계에 지금 glm-4.6 모델로 돌 수 있는 연결이 없음"
        );
        assert_eq!(meta["credRoute"]["reason"], "model");
        assert_eq!(meta["credRoute"]["model"], "glm-4.6");
        // 모델을 고르지 않은 연결을 비켜 갔으면 빈 모델 이름을 적지 않는다.
        let m = Route::Down {
            from_tier: 1,
            to_tier: 2,
            to: "b".into(),
            reason: Limit::Quota,
            model: Some(String::new()),
        };
        let (body, meta) = route_line("agent-1", "bot", &m, &name).unwrap();
        assert_eq!(
            body,
            "⤵ bot: 1단계 대신 2단계 · 「api key」(으)로 돎 — 까닭: 1단계에 지금 쓸 수 있는 연결이 없음(모델을 고르지 않은 연결이 있음)"
        );
        assert_eq!(meta["credRoute"]["reason"], "model");
        assert!(meta["credRoute"].get("model").is_none());
        let m = Route::PrefMiss {
            miss: Miss::Model,
            pref: pref_a(),
            to: "b".into(),
            harness: "claude-code".into(),
            model: Some(String::new()),
        };
        let (body, meta) = route_line("agent-1", "bot", &m, &name).unwrap();
        assert_eq!(
            body,
            "↪ bot: 선호(내 ＠풀) 대신 「api key」(으)로 돎 — 까닭: 선호한 연결의 모델을 아직 고르지 않음"
        );
        assert_eq!(meta["credRoute"]["miss"], "model");
        assert!(meta["credRoute"].get("model").is_none());
        let gone = Route::Up {
            to_tier: 1,
            to: "zzz".into(),
        };
        assert!(
            route_line("agent-1", "bot", &gone, &name).is_none(),
            "지워진 줄은 이름을 지어내지 않는다"
        );
        assert!(line_key("L", &d).starts_with(LINE_KEY_PREFIX));
    }
}
