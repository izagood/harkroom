//! S5.3 C3b-3d — `GET /agents/{id}/decide-check`: 이 사람이 이 채널에서 이 에이전트의 권한·머지 카드를 정할 수 있나(버튼을 그릴지).
//! TS `permissionRequestRoutes.ts` 와 같은 응답 네 칸(`viewerCanDecide`·`asOwner`·`decideScope`·`ownerAccountId`)을 낸다.
//! 머지 판정이 일을 보기 시작한 서버만 `mergeByWork: true` 를 더 싣는다. `requestId` 를 주면 그 카드에서 이 사람이 누를 수 있는
//! 선택지를 `card` 에 싣는다([`card`] — 단계로 정하는 에이전트만).
//!
//! - **읽기만 한다.** 판정은 3a 코어의 같은 판정 SQL(골든 `decider_*`)을 **잠그지 않고** 돌린다([`may_decide_for_unlocked`]) —
//!   버튼을 그릴지 보는 값이고, 실제 결정 때 결정 길이 tx 안에서 잠그고 다시 판정한다. 읽기 풀만 쓰므로 새 GRANT 가 없다.
//! - S1(security): 없는 채널이면 누구에게도 false·null 이다(범위·소유자 id 를 주지 않는다).
//! - n6(security): 정할 수 없고 그 채널을 볼 수도 없으면 범위·소유자를 숨긴다.
//! - 버튼은 사람 세션만 누른다 — PAT·에이전트는 판정이 통과해도 `viewerCanDecide`·`asOwner` 가 false 다.
//! - 200 응답은 `cache-control: no-store`(TS 와 같이 400 에는 붙이지 않는다).
use super::decide_approve::{ApproveArgs, can_press};
use super::decide_core::{
    DecideScope, Verdict, can_deny, channel_visible_conn, may_decide_for_unlocked, peek_request,
};
use super::decide_routes::{card_has_once, human_session, is_approve_option};
use super::decide_stage as ds;
use super::msg_read::is_uuid;
use super::readiness::Gate;
use crate::auth::RequireAccount;
use crate::directory::{form_pairs, internal, json_err};
use axum::extract::{Path, RawQuery, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

const BAD_REQUEST: &str = "agent id and channelId must be uuids";

/// TS `z.object({ id: uuid, channelId: uuid }).safeParse({ ...params, ...query })` — 쿼리의 `id` 가 경로를 덮는 것까지 같다.
/// 같은 키가 둘이면(fastify 가 배열로 읽음) 400, 모르는 키는 버린다(strict 아님).
pub fn parse(path_id: &str, raw: Option<&str>) -> Option<(String, String)> {
    let mut id: Option<String> = None;
    let mut channel: Option<String> = None;
    let mut id_seen = 0;
    let mut ch_seen = 0;
    for (k, v) in form_pairs(raw.unwrap_or("")) {
        match k.as_str() {
            "id" => {
                id_seen += 1;
                id = Some(v);
            }
            "channelId" => {
                ch_seen += 1;
                channel = Some(v);
            }
            _ => {}
        }
    }
    if id_seen > 1 || ch_seen > 1 {
        return None;
    }
    let id = id.unwrap_or_else(|| path_id.to_owned());
    let channel = channel?;
    (is_uuid(&id) && is_uuid(&channel)).then_some((id, channel))
}

/// TS `DecideScope` 문자열.
pub fn scope_str(s: &DecideScope) -> &str {
    match s {
        DecideScope::Owner => "owner",
        DecideScope::List => "list",
        DecideScope::Channel => "channel",
        DecideScope::Community => "community",
        DecideScope::SwitchOff => "switchOff",
        DecideScope::Other(o) => o.as_str(),
    }
}

/// 응답 네 칸. `hidden` 이면 범위·소유자를 null 로(n6).
pub fn body(v: &Verdict, session: bool, hidden: bool) -> Value {
    let ok = v.ok.is_some();
    json!({
        "viewerCanDecide": session && ok,
        "asOwner": session && v.ok == Some(true),
        "decideScope": if hidden { None } else { v.scope.as_ref().map(scope_str) },
        "ownerAccountId": if hidden { None } else { v.owner.as_deref() },
    })
}

/// S1 — 없는 채널의 답.
pub fn absent() -> Value {
    json!({ "viewerCanDecide": false, "asOwner": false, "decideScope": null, "ownerAccountId": null })
}

fn ok_no_store(v: &Value) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        v.to_string(),
    )
        .into_response()
}

/// 쿼리의 `requestId`. uuid 하나가 아니면 없는 것이다 — 이 칸 때문에 400 이 되지 않는다(옛 서버도 모르는 키는 버린다).
pub fn parse_request(raw: Option<&str>) -> Option<String> {
    let mut all = form_pairs(raw.unwrap_or(""))
        .into_iter()
        .filter(|(k, _)| k == "requestId")
        .map(|(_, v)| v);
    let one = all.next().filter(|v| is_uuid(v))?;
    all.next().is_none().then_some(one)
}

/// 카드에 실린 선택지. [이번 한 번]은 선택지가 아니라 `once` 칸으로 실리는 카드가 있다.
fn card_options(meta: &Value) -> Vec<&str> {
    let mut out: Vec<&str> = meta["ask"]["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| o["id"].as_str())
        .collect();
    if meta["permissionRequest"]["once"].is_object() && !out.contains(&"approve_once") {
        out.push("approve_once");
    }
    out
}

/// 어디까지인가 — 누를 것이 없으면 `none`, 7일까지 가는 것이 있으면 `week`, 나머지(거절만·한 시간 포함)는 `once`.
fn up_to(options: &[&str]) -> &'static str {
    if options.is_empty() {
        "none"
    } else if options
        .iter()
        .any(|o| *o != "approve_hour" && ds::stage_of(o) == ds::STANDING)
    {
        "week"
    } else {
        "once"
    }
}

/// 이 카드에서 `actor` 가 누를 수 있는 것과, 더 넓게 정할 수 없는 까닭. 선택지마다 누를 때와 같은 판정을 원래 카드의 버튼으로 돌린다.
///
/// 단계로 정하는 에이전트가 아니거나, 요청이 그 에이전트·채널의 것이 아니거나, 채널이나 카드를 볼 수 없으면 `None` 이다 — 셋을 가르지
/// 않는다. `stage` 는 묻는 본인의 단계다.
async fn card(
    pool: &PgPool,
    agent: &str,
    actor: &str,
    channel: &str,
    request: &str,
) -> sqlx::Result<Option<Value>> {
    if ds::gate(agent) != Gate::Open {
        return Ok(None);
    }
    let mut conn = pool.acquire().await?;
    if !channel_visible_conn(&mut conn, channel, actor).await? {
        return Ok(None);
    }
    let Some(req) = peek_request(&mut conn, request).await?.filter(|r| {
        r.agent_id.eq_ignore_ascii_case(agent)
            && r.channel_id
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case(channel))
    }) else {
        return Ok(None);
    };
    let Some(card) = req.card_message_id.as_deref() else {
        return Ok(None);
    };
    let meta: Option<Value> = sqlx::query_scalar(
        "select meta from message where id = $1::uuid and channel_id = $2::uuid and deleted_at is null",
    )
    .bind(card)
    .bind(channel)
    .fetch_optional(&mut *conn)
    .await?
    .flatten();
    let Some(meta) = meta else {
        return Ok(None);
    };
    drop(conn);
    let (has_once, once) = card_has_once(pool, card, "approve_once").await?;
    let mut conn = pool.acquire().await?;
    let asker = ds::card_asker(&mut conn, request).await?;
    let asker = asker.as_deref();
    let ch = Some(channel);
    let need = |stage| ds::Need::card(stage, asker);
    let for_once = may_decide_for_unlocked(&mut conn, agent, actor, ch, need(ds::ONCE)).await?;
    let standing = may_decide_for_unlocked(&mut conn, agent, actor, ch, need(ds::STANDING)).await?;
    let offered = card_options(&meta);
    let mut options = Vec::new();
    // 단계가 모자라 못 누르는 것이 있나.
    let mut short = false;
    for o in &offered {
        let v = if ds::stage_of(o) == ds::ONCE {
            &for_once
        } else {
            &standing
        };
        short |= v.ok.is_none();
        let ok = if *o == "deny" {
            can_deny(&req, v)
        } else {
            let first = *o == "approve_once";
            let args = ApproveArgs {
                agent_id: &req.agent_id,
                request_id: request,
                actor_id: actor,
                option: o,
                has_once: first && has_once,
                once: once.as_ref().filter(|_| first),
                bundle_message_id: None,
                mirror_message_id: None,
                chat: None,
            };
            is_approve_option(o) && can_press(&mut conn, &req, args, v).await?
        };
        if ok {
            options.push(*o);
        }
    }
    // 단계를 다 받았어도 정할 수 없는 사람(소유자가 나누지 않음·게스트·꺼짐)에게는 시킨 사람이나 단계를 까닭으로 대지 않는다.
    let base = ds::Need::stage(0);
    let open = may_decide_for_unlocked(&mut conn, agent, actor, ch, base).await?;
    let why = match (open.ok, asker) {
        (Some(false), None) => Some("asker_unknown"),
        (Some(false), Some(a)) if !a.eq_ignore_ascii_case(actor) => Some("not_asker"),
        (Some(false), _) if short => Some("stage"),
        _ => None,
    };
    let stage = ds::stage_in(&mut conn, agent, actor, channel).await?;
    Ok(Some(json!({
        "upTo": up_to(&options), "options": options, "why": why,
        "stage": (1..=3).contains(&stage).then_some(stage),
    })))
}

async fn check(
    pool: &PgPool,
    agent: &str,
    actor: &str,
    channel: &str,
    session: bool,
    request: Option<&str>,
) -> sqlx::Result<Value> {
    let mut conn = pool.acquire().await?;
    let exists = sqlx::query("select 1 from channel where id = $1::uuid")
        .bind(channel)
        .fetch_optional(&mut *conn)
        .await?
        .is_some();
    if !exists {
        return Ok(absent());
    }
    let v = may_decide_for_unlocked(
        &mut conn,
        agent,
        actor,
        Some(channel),
        ds::Need::stage(ds::ONCE),
    )
    .await?;
    let hidden = v.ok.is_none() && !channel_visible_conn(&mut conn, channel, actor).await?;
    let mut b = body(&v, session, hidden);
    // 머지 판정이 일을 보면 표지 없는 옛 머지 카드의 오래 가는 승인은 막힌다 — 화면이 그 버튼을 두지 않게 알린다.
    if super::card_work::merge_on() {
        b["mergeByWork"] = json!(true);
    }
    drop(conn);
    // 버튼은 사람 세션만 누른다 — 그 밖에는 카드를 묻는 답도 없다.
    if let Some(request) = request.filter(|_| session)
        && let Some(c) = card(pool, agent, actor, channel, request).await?
    {
        b["card"] = c;
    }
    Ok(b)
}

/// `GET /agents/{id}/decide-check?channelId=&requestId=`.
pub async fn decide_check(
    State(pool): State<Arc<PgPool>>,
    RequireAccount(me, auth): RequireAccount,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    let Some((agent, channel)) = parse(&id, raw.as_deref()) else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", BAD_REQUEST);
    };
    let session = human_session(&me, &auth);
    let request = parse_request(raw.as_deref());
    match check(&pool, &agent, &me.id, &channel, session, request.as_deref()).await {
        Ok(v) => ok_no_store(&v),
        Err(e) => internal(e),
    }
}

/// 코어 라우터에 합칠 줄 — 읽기 풀만 쓴다(`msg_read.rs` 와 같은 길: 인증은 `route_layer`, CORS 는 `layer`).
pub fn routes(
    pool: PgPool,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PgPool>>::new()
        .get("/agents/{id}/decide-check", decide_check)
        .get(
            "/agents/{id}/permission-requests/{request}/work",
            super::card_work::view_route,
        )
        .map(|r| {
            r.route_layer(axum::middleware::from_fn_with_state(
                auth,
                crate::auth::layer,
            ))
            .layer(axum::middleware::from_fn_with_state(
                cors,
                crate::cors::layer,
            ))
        })
        .finish();
    crate::route_table::Routes {
        router: t.router.with_state(Arc::new(pool)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
    const C: &str = "1f8fad5b-d9cb-469f-a165-70867728950e";

    #[test]
    fn parse_like_zod() {
        assert_eq!(
            parse(A, Some(&format!("channelId={C}"))),
            Some((A.into(), C.into()))
        );
        assert_eq!(parse(A, None), None, "channelId 없음");
        assert_eq!(parse(A, Some("channelId=x")), None);
        assert_eq!(parse("x", Some(&format!("channelId={C}"))), None);
        assert_eq!(
            parse(A, Some(&format!("channelId={C}&channelId={C}"))),
            None,
            "같은 키 둘"
        );
        assert_eq!(
            parse(A, Some(&format!("channelId={C}&extra=1"))),
            Some((A.into(), C.into())),
            "모르는 키는 버림"
        );
        // 쿼리 `id` 가 경로를 덮는다(TS `{ ...params, ...query }`).
        assert_eq!(
            parse("x", Some(&format!("id={A}&channelId={C}"))),
            Some((A.into(), C.into()))
        );
    }

    #[test]
    fn a_bad_request_id_is_no_request_id() {
        let q = |s: &str| parse_request(Some(s));
        assert_eq!(q(&format!("channelId={C}&requestId={A}")), Some(A.into()));
        assert_eq!(q(&format!("channelId={C}")), None);
        assert_eq!(q("requestId=x"), None);
        assert_eq!(q(&format!("requestId={A}&requestId={A}")), None);
        assert_eq!(parse_request(None), None);
    }

    #[test]
    fn up_to_follows_the_widest_option() {
        assert_eq!(up_to(&[]), "none");
        assert_eq!(up_to(&["deny"]), "once");
        assert_eq!(up_to(&["approve_once", "approve_hour", "deny"]), "once");
        assert_eq!(up_to(&["approve_work", "deny"]), "week");
        assert_eq!(up_to(&["approve", "deny"]), "week");
    }

    #[test]
    fn the_once_box_counts_as_an_option() {
        let m = json!({ "ask": { "options": [{ "id": "deny" }] }, "permissionRequest": { "once": {} } });
        assert_eq!(card_options(&m), ["deny", "approve_once"]);
        assert!(card_options(&json!({})).is_empty());
    }

    #[test]
    fn body_hides_and_needs_session() {
        let v = Verdict {
            ok: Some(true),
            owner: Some(A.into()),
            scope: Some(DecideScope::SwitchOff),
        };
        assert_eq!(
            body(&v, true, false),
            json!({"viewerCanDecide":true,"asOwner":true,"decideScope":"switchOff","ownerAccountId":A})
        );
        assert_eq!(
            body(&v, false, false),
            json!({"viewerCanDecide":false,"asOwner":false,"decideScope":"switchOff","ownerAccountId":A})
        );
        let no = Verdict {
            ok: None,
            owner: Some(A.into()),
            scope: Some(DecideScope::Channel),
        };
        assert_eq!(body(&no, true, true), absent());
        assert_eq!(body(&no, true, false)["decideScope"], "channel");
    }
}
