//! 오퍼레이터가 턴을 띄울 때 그 턴의 **실행 자격**을 서버에 묻는 두 길과, 그 자격의 한도를 알리는 길 하나. 길 이름의 `exec-combo` 는 옛 이름이 남은 것이다 —
//! 고르는 것은 자격 줄([`super::agent_exec_credential`])이다.
//!
//! - `GET /agent/exec-combo?threadRootId=` (기동 답) → `{comboId: null, credentialId, kind: "pool"|"key"|"none", accountPool}`.
//!   러너를 어떤 모드로 띄울지 고르는 **길잡이**다. 주소·비밀 id·값은 싣지 않는다. 허락이 아니다 — 값은 아래 길만 준다.
//!   러너는 이 물음을 턴 자리(`POST /agent/turn-slots`)에서 **임대 발급 전에** 한다 — 그래서 임대 값을 읽을 수 없고 길잡이로만 고른다.
//!   그 턴의 정본은 임대 발급 tx 가 고른 값이다(X3a, [`super::lease_pick::pick_for_lease`]).
//! - `POST /agent/exec-combo/credential` `{leaseId, token}` (턴 답) → 풀이면 이름만, 키면 주소와 값. 임대에 값이 있으면
//!   그 줄을 **읽기만** 한다(다시 고르지 않고 지금 조건으로 다시 판정만 — [`turn_leased`]).
//!   소유자가 시키지 않은 턴이면 답에 「중계로만」 칸이 붙거나, 고른 줄이 키일 때 거절될 수 있다([`super::relay_others`]).
//!   인자는 임대뿐이다. 어느 스레드·자격·비밀인지는 **서버가 임대에서** 고른다 — 본문의 다른 칸(`secretId`·`comboId`·
//!   `threadRootId`·`baseUrl`·`name`)은 읽지 않는다.
//! - `POST /agent/exec-combo/credential/limit` `{leaseId, token, reason: "quota", untilMs, pool | local: true}` (한도 알림) → `{ok, marked}`.
//!   러너가 그 턴이 쓴 구독(풀) 줄 또는 로컬 줄(H12-A, 서버 풀 없이 기기 로그인으로 돈 턴)의 사용 한도를 알린다. 줄은 **서버가 임대에서** 읽는다([`limit`]) — 몸에 줄 id 칸은 없다.
//!
//! 약속:
//! - 고르는 순서는 스레드 고정 → 에이전트 기본 → 로컬(`kind: none`)이다. 답의 `comboId` 칸은 늘 `null` 이다(오퍼레이터와의
//!   답 꼴 약속이라 칸은 남긴다).
//! - 키 줄의 값은 `agent_secret_reveal` 의 거절 사슬(만료 → 소유자 비활성 → `not_granted` → `not_own_agent` → `wrong_channel` →
//!   `wrong_operator` → `grant_suspended` → `no_value`)을 **그대로** 지나야 열린다. 속도 제한도 그 길과 같은 통이다.
//! - 값을 준 것·막은 것은 `secret_access_log` 한 줄로 남는다(그 길과 같다). 답은 전부 `cache-control: no-store`.
//! - 오퍼레이터를 거친 에이전트만(403 `forbidden`). 키링이 없으면 턴 답은 409(`secret_store_disabled`·`secret_key_mismatch`).
//! - 칸 권한은 [`super::agent_exec_credential::AGENT_EXEC_CREDENTIAL_PRIVILEGES`] — 쓰기 풀에 하나라도 없으면 `main.rs` 가
//!   두 길을 끈다(404 — 오퍼레이터는 그것을 로컬로 읽는다). 소유자가 시키지 않은 턴에는 404 대신 오류다([`credential_off`]).
use super::agent_exec_credential as xc;
use super::agent_secret_reveal::{
    AgentSecretRevealState, Revealed, Sel, no_store, read_lease, reveal_body, reveal_with,
};
use super::grant_reads::{parse_query, through_operator};
use super::relay_others::Asker;
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err, json_ok};
use axum::extract::{FromRequestParts, RawQuery, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

/// 자격 없음 — 오퍼레이터는 로컬 설정 길을 그대로 쓴다.
pub const NONE_BODY: &str = r#"{"comboId":null,"kind":"none","accountPool":null}"#;

fn denied_code(code: &str) -> Response {
    no_store(json_err(
        StatusCode::FORBIDDEN,
        code,
        &format!("exec combo not usable: {code}"),
    ))
}

const FORBIDDEN: &str = "only an agent through its operator can do this";

/// `GET /agent/exec-combo?threadRootId=`.
pub async fn startup(
    State(st): State<Arc<AgentSecretRevealState>>,
    RequireAccount(me, auth): RequireAccount,
    RawQuery(raw): RawQuery,
) -> Response {
    if !through_operator(&me, &auth) {
        return json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN);
    }
    let Some(q) = parse_query(raw.as_deref(), &[], &["threadRootId"]) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "threadRootId: Invalid uuid",
        );
    };
    let root = q[0].as_deref();
    let Some(op) = auth.operator.as_ref() else {
        return json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN);
    };
    match startup_with_harness(&st, &me.id, &op.id, root).await {
        Err(e) => internal(e),
        Ok((Startup::Chosen(Err(d)), _)) => denied_code(d.code()),
        Ok((Startup::Chosen(Ok(c)), h)) => {
            no_store(json_ok(xc::kind_body_with_harness(&c, h.as_deref())))
        }
    }
}

/// 기동 답.
pub enum Startup {
    Chosen(Result<xc::Chosen, xc::Denial>),
}

/// 기동 답 — 단계 고르기(`on`), 아니면 스레드 고정 → 에이전트 기본 → 한 번도 설정 안 했으면 로컬. 읽기만 한다.
pub async fn startup_credential(
    st: &AgentSecretRevealState,
    agent_id: &str,
    operator_id: &str,
    root: Option<&str>,
) -> sqlx::Result<Startup> {
    Ok(startup_with_harness(st, agent_id, operator_id, root)
        .await?
        .0)
}

/// [`startup_credential`] 에 고른 줄의 하네스를 같이 돌려준다(H4). 하네스는 단계 고르기가 줄 하네스 판으로 골랐을 때만 있다 —
/// 지금 고르기(위치 순서)·로컬은 `None` 이라 오퍼레이터가 정의 하네스로 본다(지금 그대로).
pub async fn startup_with_harness(
    st: &AgentSecretRevealState,
    agent_id: &str,
    operator_id: &str,
    root: Option<&str>,
) -> sqlx::Result<(Startup, Option<String>)> {
    // AG3 그림자 — 새 고르기 규칙이 냈을 답을 따로 견줘 적는다(꺼져 있으면 아무것도 안 한다). 답은 그대로다.
    super::run_resolve::shadow(&st.write, agent_id, operator_id, root, None);
    // N3 — 조용한 기다림이 켜진 에이전트(`agent_id` 는 인증된 계정이다)만 「이 기기에 그 단계 줄이 없는 기다림」을 따로 답한다.
    let quiet = super::turn_lease_routes::parse_quiet_wait(super::switches::read_for(
        &super::switches::TIER_WAIT_QUIET,
        Some(agent_id),
    ));
    let (verdict, harness, waits) =
        choose_line(st, agent_id, operator_id, root, None, quiet).await?;
    // X0 E6 재료 — 기동 답이 고른 줄을 적는다(임대 값과 이어 불일치를 센다). 답은 그대로다.
    let (id, pick) = match &verdict {
        Ok(_) if waits => (None, STARTUP_PICK_TIER_WAIT),
        Ok(c) => (
            c.id(),
            if matches!(c, xc::Chosen::Local { .. }) {
                "local"
            } else {
                "line"
            },
        ),
        Err(d) => (None, d.code()),
    };
    let reason = verdict.as_ref().err().map(|d| d.reason());
    super::measure::record(super::measure::startup_pick_event(
        agent_id,
        operator_id,
        root,
        id,
        pick,
        reason,
    ));
    Ok((Startup::Chosen(verdict), harness))
}

/// 임대 밖에서 자격 줄을 고른다 — 기동 답, 임대에 줄이 없는 턴 답, 키 상한 뒤 다시 고르기가 모두 이것을 쓴다.
///
/// P1(s45) — 단계 고르기가 `on` 이면 임대 발급과 같은 고르기([`super::cred_tier::startup_guide`])다. 러너의 자격 모드는 기동 답
/// 하나로 정해지므로 다른 순서로 답하면 임대 줄과 모드가 갈린다(s42). 꺼짐·빈 목록·어느 단계도 못 씀이면 정한 줄 하나
/// (스레드 고정 → 에이전트 기본 → 로컬)를 판정해 답한다 — 그 줄이 한도여도 그대로 답하고, 한도 대기 길이 받는다.
///
/// `wait_off_device` — 기동 답이 조용한 기다림(`HARKROOM_TIER_WAIT_QUIET`)을 켠 에이전트일 때만 참이다. 그때 「기다림인데 그 단계의
/// 줄이 이 기기에 없음」([`super::cred_tier::waits_off_device`])이면 정한 줄을 판정하지 않고 [`wait_off_device_answer`] 로 답한다
/// (셋째 값이 참). 기본 줄은 늘 첫 단계의 첫 줄이라, 그 경우의 정한 줄은 이 기기에 없는 줄이어서 `combo_unusable` 로 턴이 바로
/// 실패했다 — 임대 발급의 기다림(409 `credential_tier_wait`)까지 가지 못했다. 임대가 있는 턴 답은 늘 거짓으로 부른다(지금 그대로).
async fn choose_line(
    st: &AgentSecretRevealState,
    agent_id: &str,
    operator_id: &str,
    root: Option<&str>,
    lease_channel: Option<&str>,
    wait_off_device: bool,
) -> sqlx::Result<(Result<xc::Chosen, xc::Denial>, Option<String>, bool)> {
    use super::cred_tier::StartupGuide;
    match super::cred_tier::startup_guide(&st.write, agent_id, root, operator_id, lease_channel)
        .await?
    {
        Some(StartupGuide::Line(c, h)) => return Ok((Ok(c), h, false)),
        Some(StartupGuide::WaitOffDevice { .. }) if wait_off_device => {
            return Ok((Ok(wait_off_device_answer()), None, true));
        }
        _ => {}
    }
    let judged =
        xc::resolve_and_judge(&st.write, agent_id, operator_id, root, lease_channel).await?;
    // 스레드 없는 물음(정리 회차·러너 기동)은 기본 줄 하나로 끝내지 않는다 — 기본 줄이 다른 기기·다른 하네스의 것이거나 기본 표지가
    // 없어도 이 기기에서 쓸 구독이 목록에 있으면 그 줄이다. 없으면 기본 줄의 판정(거절 포함) 그대로다. 기본이 키 줄이면 바꾸지 않는다.
    if root.is_none()
        && !matches!(judged.verdict, Ok(xc::Chosen::Key { .. }))
        && let Some((c, h)) =
            super::cred_tier::threadless_guide(&st.write, agent_id, operator_id).await?
    {
        return Ok((Ok(c), h, false));
    }
    Ok((judged.verdict, None, false))
}

/// 기동 답의 측정 줄(`startup_pick`)에서 「이 기기에 그 단계 줄이 없는 기다림」을 가리키는 글자.
pub const STARTUP_PICK_TIER_WAIT: &str = "tier_wait";

/// 「기다림인데 그 단계의 줄이 이 기기에 없음」의 기동 답 — 줄 없는 로컬(`kind: none`). 허락이 아니다: 이 답은 러너의 모드를
/// 바꾸지 않게 할 뿐이고(오퍼레이터는 `none` 을 「이 기기 설정 그대로」로 읽는다), 그 턴은 임대 발급이 같은 고르기로 기다림(409)을
/// 내 시작하지 않는다. 풀 이름·키 주소·다른 기기의 줄 id 는 싣지 않는다.
pub fn wait_off_device_answer() -> xc::Chosen {
    xc::Chosen::Local { id: None }
}

/// `{leaseId: uuid, token: 1–200}` — 다른 칸은 읽지 않는다.
pub fn parse_body(v: &Value) -> Option<(String, String)> {
    let o = v.as_object()?;
    let lease_id = o.get("leaseId")?.as_str()?;
    if !crate::lists::is_zod_uuid(lease_id) {
        return None;
    }
    let token = o.get("token")?.as_str()?;
    if !(1..=200).contains(&super::secret_writes::len16(token)) {
        return None;
    }
    Some((lease_id.to_owned(), token.to_owned()))
}

/// 턴 답의 결과. 값은 `CredentialKey` 에만 있다.
pub enum Answer {
    /// 임대가 없거나 이 에이전트·오퍼레이터의 것이 아니거나 끝났다.
    LeaseInvalid,
    /// 값 사슬에서 막혔다(코드·상태는 `/agent/secrets/reveal` 과 같다).
    Secret(super::agent_secret_reveal::RevealDenial),
    /// 자격 줄(CR2)로 고른 로컬·풀 — 몸은 `xc::kind_body`.
    Chosen(xc::Chosen),
    /// 자격 줄을 쓸 수 없다.
    Refused(xc::Denial),
    /// 자격 줄의 키 — 값 사슬을 지났다.
    CredentialKey {
        credential_id: String,
        secret_id: String,
        base_url: String,
        model: Option<String>,
        env: harkroom_proto::exec_key_env::ExtraEnv,
        reveal: zeroize::Zeroizing<String>,
    },
    /// 고른 줄이 키인데 소유자가 시키지 않은 턴에는 내주지 않는다(`relay_others`, 스위치 `refuse`) — 상한 판정·값 사슬에 들어가지 않았다.
    KeyOwnerOnly,
    /// 그 키가 오늘 상한에 닿았다(`key_budget`, 스위치 `on`) — 값 사슬에 들어가지 않았다.
    KeyCap,
}

/// 소유자가 시킨 턴의 답([`turn_credential_for`] 에 `Asker::Owner`). 시험이 쓴다 — 요청 길은 누가 시켰는지 보고
/// [`turn_credential_for`] 를 부른다.
pub async fn turn_credential_as_owner(
    st: &AgentSecretRevealState,
    agent_id: &str,
    operator_id: &str,
    lease_id: &str,
    token: &str,
) -> sqlx::Result<Answer> {
    turn_credential_for(st, agent_id, operator_id, lease_id, token, Asker::Owner).await
}

/// 턴 답 — 임대에서 스레드를 찾고 자격 줄을 고른다. 키 줄이면 값 사슬을 지난다. `asker` 는 누가 시킨 턴인가 —
/// 키 줄을 내줄지 정하고, 키 하루 상한을 보고([`super::key_budget::Turn`]), 키를 내주기 전에 사용량 줄을 만든다([`super::relay_usage::open`]).
pub async fn turn_credential_for(
    st: &AgentSecretRevealState,
    agent_id: &str,
    operator_id: &str,
    lease_id: &str,
    token: &str,
    asker: Asker,
) -> sqlx::Result<Answer> {
    let now_ms = super::msg_post::now_ms();
    let now = super::msg_post::iso_ms(now_ms);
    let Some(lease) = read_lease(st, agent_id, operator_id, lease_id, token, &now).await? else {
        return Ok(Answer::LeaseInvalid);
    };
    super::run_resolve::shadow(
        &st.write,
        agent_id,
        operator_id,
        Some(&lease.thread_root_id),
        Some(&lease.channel_id),
    );
    // X3a(D10) — 발급 때 고른 줄이 임대에 있으면 그 줄을 읽기만 한다(다시 고르지 않는다). 없으면(발급 때 고르기가 꺼진 서버·
    // 발급 때 빈 칸·옛 임대) 예전처럼 여기서 고르고 적는다.
    let leased = if super::lease_pick::lease_pick_enabled() {
        lease_credential(&st.write, &lease.id).await?
    } else {
        None
    };
    let answer = match leased.as_deref() {
        Some(id) => turn_leased(st, agent_id, operator_id, lease, id, asker, now_ms, &now).await?,
        None => turn_chosen(st, agent_id, operator_id, lease, None, asker, now_ms, &now).await?,
    };
    // 임대 값이 있으면 칸은 비지 않았다 — 셈은 빈 칸 길만 센다.
    if leased.is_none() {
        count_gap(agent_id, lease_id, &answer);
    }
    Ok(answer)
}

/// 임대에 적힌 자격 줄(X3a). `secret_turn_lease.credential_id` 읽기 권한은 발급 때 고르기를 켤 때 이미 봤다.
pub(crate) const LEASE_CREDENTIAL_SQL: &str =
    "select credential_id::text from secret_turn_lease where id = $1::uuid";

async fn lease_credential(w: &PgPool, lease_id: &str) -> sqlx::Result<Option<String>> {
    Ok(
        sqlx::query_scalar::<_, Option<String>>(LEASE_CREDENTIAL_SQL)
            .bind(lease_id)
            .fetch_optional(w)
            .await?
            .flatten(),
    )
}

/// 키 줄의 지금 주소·모델·env 와 살아 있는 키 판 — 한 문장이라 한 순간의 짝이다. `$1` 자격 줄 · `$2` 비밀.
const LINE_NOW_SQL: &str = "select k.base_url, k.model, k.env::text, \
            (select max(v.version) from secret_version v \
              where v.secret_id = k.secret_id and v.revoked_at is null and v.sealed is not null) \
       from exec_credential c join exec_key_link k on k.id = c.key_link_id \
      where c.id = $1::uuid and k.secret_id = $2::uuid";

/// [`LINE_NOW_SQL`] 의 (주소, 모델, env, 키 판).
type LineNow = (String, Option<String>, Option<String>, Option<i32>);

/// 고른 키 줄의 값을 꺼낸다. 줄을 읽은 뒤 그 설정이나 키가 바뀌었으면 꺼낸 값을 버리고 `None` — 주소와 키는 늘 같은 때의 짝으로
/// 나간다. `line` 은 읽어 둔 (주소, 비밀, 모델, env).
#[allow(clippy::too_many_arguments)]
async fn reveal_line(
    st: &AgentSecretRevealState,
    agent_id: &str,
    operator_id: &str,
    lease: &super::agent_secret_reveal::Lease,
    credential_id: &str,
    line: (
        &str,
        &str,
        &Option<String>,
        &super::exec_key_enter::StoredEnv,
    ),
    now_ms: i64,
    now: &str,
) -> sqlx::Result<Option<Revealed>> {
    let (base_url, secret_id, model, env) = line;
    let revealed = reveal_with(
        st,
        st.keyring.as_ref(),
        agent_id,
        operator_id,
        Some(lease.clone()),
        Sel::Id(secret_id),
        true,
        now_ms,
        now,
    )
    .await?;
    let Revealed::Ok { version, .. } = &revealed else {
        return Ok(Some(revealed));
    };
    let cur: Option<LineNow> = sqlx::query_as(LINE_NOW_SQL)
        .bind(credential_id)
        .bind(secret_id)
        .fetch_optional(&st.write)
        .await?;
    let same = cur.is_some_and(|(url, m, e, v)| {
        // 읽어 둔 주소는 판정이 정규화한 것이다 — 같은 꼴로 견준다.
        super::exec_combo::base_url_ok(&url).as_deref() == Some(base_url)
            && m == *model
            && v == Some(*version)
            && super::exec_key_enter::StoredEnv::read(e.as_deref()).as_ref() == Some(env)
    });
    Ok(same.then_some(revealed))
}

/// 임대 값의 줄로 답한다(X3a) — 고르지 않고, 그 줄을 지금 조건(허용 목록·기기 주인·폐기·하네스·채널)으로 다시 판정만 한다.
///
/// - 임대 줄이 정본이다(P1 s45). 사람·에이전트가 고른 스레드 자격은 발급 때 이미 봤고, 발급 뒤 바꾼 것은 다음 턴부터 따른다.
/// - 판정에서 막히면 `Refused` — 임대 값은 그대로 둔다(지우지 않는다).
/// - 키는 그 줄로 값 사슬을 지난다.
/// - 키가 오늘 상한에 닿았으면 표지를 적고 [`turn_chosen`] 으로 다음 키 줄을 고른다 — 그때만 임대 값이 새 줄로 바뀐다(상한
///   표지가 그 까닭으로 남는다). 표지를 적지 않는 서버(`cred_limit::marks_on` 거짓)는 상한 답이다.
#[allow(clippy::too_many_arguments)]
async fn turn_leased(
    st: &AgentSecretRevealState,
    agent_id: &str,
    operator_id: &str,
    lease: super::agent_secret_reveal::Lease,
    credential_id: &str,
    asker: Asker,
    now_ms: i64,
    now: &str,
) -> sqlx::Result<Answer> {
    use super::agent_secret_reveal::RevealDenial;
    let root = lease.thread_root_id.clone();
    let channel = lease.channel_id.clone();
    let lease_id = lease.id.clone();
    let credential_id = credential_id.to_owned();
    let mut edited = false;
    loop {
        let row = {
            let mut c = st.write.acquire().await?;
            xc::resolve_id_on(&mut c, agent_id, &root, operator_id, &credential_id).await?
        };
        let (base_url, secret_id, model, env) = match xc::judge(&row, operator_id, Some(&channel)) {
            Err(d) => return Ok(Answer::Refused(d)),
            Ok(xc::Chosen::Key {
                base_url,
                secret_id,
                model,
                env,
                ..
            }) => (base_url, secret_id, model, env),
            Ok(c) => return Ok(Answer::Chosen(c)),
        };
        if asker == Asker::OthersNoKey {
            return Ok(Answer::KeyOwnerOnly);
        }
        let others = asker == Asker::Others;
        if super::key_budget::gate(super::key_budget::Turn {
            lease_id: &lease_id,
            agent_id,
            channel_id: &channel,
            thread_root_id: &root,
            credential_id: &credential_id,
            others,
        })
        .await?
            == super::key_budget::Gate::Refuse
        {
            if super::cred_limit::marks_on() {
                super::cred_limit::mark_key_cap(&st.write, &credential_id, now_ms).await?;
                let capped = Some(credential_id);
                return turn_chosen(st, agent_id, operator_id, lease, capped, asker, now_ms, now)
                    .await;
            }
            return Ok(Answer::KeyCap);
        }
        let line = (base_url.as_str(), secret_id.as_str(), &model, &env);
        let revealed = reveal_line(
            st,
            agent_id,
            operator_id,
            &lease,
            &credential_id,
            line,
            now_ms,
            now,
        )
        .await?;
        let Some(revealed) = revealed else {
            // 꺼내는 사이에 줄이 고쳐졌다 — 꺼낸 키를 버리고 한 번만 처음부터 다시 한다.
            if edited {
                return Ok(Answer::Refused(xc::Denial::Unusable));
            }
            edited = true;
            continue;
        };
        return Ok(match revealed {
            Revealed::Denied(RevealDenial::NotFound) => Answer::Refused(xc::Denial::Unusable),
            Revealed::Denied(d) => Answer::Secret(d),
            Revealed::Ok {
                secret,
                version,
                value,
            } => {
                // 추가 env 를 못 열면 그 줄을 쓰지 않는다 — 빠진 채로 돌리지 않는다.
                let Some(env) = env.open(st.keyring.as_ref(), &secret_id) else {
                    return Ok(Answer::Refused(xc::Denial::Unusable));
                };
                if others {
                    super::relay_usage::open(&st.write, &lease_id, &secret_id, &credential_id)
                        .await?;
                }
                super::key_budget::turn_key(super::key_budget::Turn {
                    lease_id: &lease_id,
                    agent_id,
                    channel_id: &channel,
                    thread_root_id: &root,
                    credential_id: &credential_id,
                    others,
                });
                Answer::CredentialKey {
                    credential_id,
                    secret_id,
                    base_url,
                    model,
                    env,
                    reveal: zeroize::Zeroizing::new(reveal_body(
                        &secret.id,
                        &secret.name,
                        &secret.kind,
                        secret.filename.as_deref(),
                        version,
                        value.as_bytes(),
                    )),
                }
            }
        });
    }
}

/// 이 턴이 실제 쓴 자격 줄 id 를 그 임대에 적는다(s307 ②, 마이그레이션 217). 표시용 칸이라 실패해도 턴을 막지 않는다 —
/// 칸 권한(`update (credential_id)`)이 아직 없으면 기록만 남기고 넘어간다.
pub(crate) const RECORD_LEASE_CREDENTIAL_SQL: &str =
    "update secret_turn_lease set credential_id = $2::uuid where id = $1::uuid";

/// X0 — 턴 답이 임대 자격 칸을 비워 두는 길을 센다(E1·E3·E4). 답은 그대로다.
fn count_gap(agent_id: &str, lease_id: &str, answer: &Answer) {
    use super::measure::{LeaseGap, lease_gap};
    let (cause, sub) = match answer {
        Answer::KeyCap => (LeaseGap::KeyNotRevealed, "key_cap"),
        Answer::KeyOwnerOnly => (LeaseGap::KeyNotRevealed, super::relay_others::KEY_CODE),
        Answer::Secret(d) => (LeaseGap::KeyNotRevealed, d.code()),
        Answer::Refused(d) => (LeaseGap::Refused, d.code()),
        Answer::Chosen(c) if c.id().is_none() => (LeaseGap::Unset, "local_no_id"),
        _ => return,
    };
    lease_gap(agent_id, Some(lease_id), cause, sub);
}

async fn record_lease_credential(w: &PgPool, agent_id: &str, lease_id: &str, credential_id: &str) {
    if let Err(e) = sqlx::query(RECORD_LEASE_CREDENTIAL_SQL)
        .bind(lease_id)
        .bind(credential_id)
        .execute(w)
        .await
    {
        super::measure::lease_gap(
            agent_id,
            Some(lease_id),
            super::measure::LeaseGap::NoteFailed,
            "record_error",
        );
        eprintln!("exec-combo credential: lease credential not recorded: {e}");
    }
}

/// 지금 임대에 적힌 하네스(X5b) — 하네스 집합 고르기가 켜졌을 때만 읽는다(그 칸 권한을 그때만 확인했다).
const LEASE_HARNESS_SQL: &str = "select harness from secret_turn_lease where id = $1::uuid";

/// 임대의 스레드·채널로 자격 줄을 고른다([`choose_line`]). 키는 값 사슬을 지난 뒤에만 값을 내준다.
///
/// 키가 오늘 상한에 닿아 거절되면 그 줄에 표지를 적고 **같은 물음에서** 다시 고른다(줄마다 한 번). `capped` 는 부르는 쪽이 이미
/// 상한으로 거절한 키 줄(임대 값의 키)이다. 다시 고른 줄이 키가 아니거나 이 턴과 하네스가 다르면 상한 답 그대로다 — 이 물음은
/// 키 방식으로 이미 뜬 러너의 것이라 그 줄로는 돌 수 없다. 표지가 남았으니 다음 턴의 기동 답이 그 줄을 고른다.
#[allow(clippy::too_many_arguments)]
async fn turn_chosen(
    st: &AgentSecretRevealState,
    agent_id: &str,
    operator_id: &str,
    lease: super::agent_secret_reveal::Lease,
    capped: Option<String>,
    asker: Asker,
    now_ms: i64,
    now: &str,
) -> sqlx::Result<Answer> {
    use super::agent_secret_reveal::RevealDenial;
    use super::{cred_limit, cred_line};
    let root = lease.thread_root_id.clone();
    let channel = lease.channel_id.clone();
    let lease_id = lease.id.clone();
    // 이 물음에서 상한으로 거절된 키 줄 — 맨 앞이 처음 고른 줄이다.
    let mut capped: Vec<String> = capped.into_iter().collect();
    let others = asker == Asker::Others;
    let mut edited = false;
    loop {
        let (verdict, harness, _) = choose_line(
            st,
            agent_id,
            operator_id,
            Some(&root),
            Some(&channel),
            false,
        )
        .await?;
        let (credential_id, base_url, secret_id, model, env) = match verdict {
            Err(d) => return Ok(Answer::Refused(d)),
            Ok(xc::Chosen::Key {
                id,
                base_url,
                secret_id,
                model,
                env,
            }) => (id, base_url, secret_id, model, env),
            Ok(_) if !capped.is_empty() => return Ok(Answer::KeyCap),
            Ok(c) => {
                if let Some(id) = c.id() {
                    record_lease_credential(&st.write, agent_id, &lease_id, id).await;
                }
                return Ok(Answer::Chosen(c));
            }
        };
        if asker == Asker::OthersNoKey {
            return Ok(Answer::KeyOwnerOnly);
        }
        // 이미 거절된 줄로 돌아왔다(다른 줄이 없다) — 상한 답이다.
        if capped.contains(&credential_id) {
            return Ok(Answer::KeyCap);
        }
        // 다시 고른 줄의 하네스가 이 턴이 이미 도는 하네스와 다르면 그 줄로는 못 돈다.
        if !capped.is_empty()
            && let Some(h) = &harness
        {
            let running: Option<String> = sqlx::query_scalar(LEASE_HARNESS_SQL)
                .bind(&lease_id)
                .fetch_one(&st.write)
                .await?;
            if running.is_some_and(|r| r != *h) {
                return Ok(Answer::KeyCap);
            }
        }
        // KB4 — 스위치가 `on` 이고 이 키가 오늘 상한에 닿았으면 값 사슬 앞에서 거절한다(사람이 직접 부른 턴은 제외. 소유자가
        // 시키지 않은 턴이면 직접 불렀어도 제외하지 않는다).
        // 꺼짐·그림자·상한 없음은 바로 통과한다.
        if super::key_budget::gate(super::key_budget::Turn {
            lease_id: &lease_id,
            agent_id,
            channel_id: &channel,
            thread_root_id: &root,
            credential_id: &credential_id,
            others,
        })
        .await?
            == super::key_budget::Gate::Refuse
        {
            if cred_limit::marks_on() && capped.len() < super::exec_credential::ORDER_MAX {
                cred_limit::mark_key_cap(&st.write, &credential_id, now_ms).await?;
                capped.push(credential_id);
                continue;
            }
            return Ok(Answer::KeyCap);
        }
        let line = (base_url.as_str(), secret_id.as_str(), &model, &env);
        let revealed = reveal_line(
            st,
            agent_id,
            operator_id,
            &lease,
            &credential_id,
            line,
            now_ms,
            now,
        )
        .await?;
        let Some(revealed) = revealed else {
            // 꺼내는 사이에 줄이 고쳐졌다 — 꺼낸 키를 버리고 한 번만 처음부터 다시 한다.
            if edited {
                return Ok(Answer::Refused(xc::Denial::Unusable));
            }
            edited = true;
            continue;
        };
        return Ok(match revealed {
            // 판정과 읽기 사이에 비밀이 지워졌다 — 이름으로 다시 찾지 않는다.
            Revealed::Denied(RevealDenial::NotFound) => Answer::Refused(xc::Denial::Unusable),
            // 부여·채널·속도 제한 등으로 막혔다 — 그 턴은 막힌다. 다른 줄·로컬로 넘어가지 않는다.
            Revealed::Denied(d) => Answer::Secret(d),
            Revealed::Ok {
                secret,
                version,
                value,
            } => {
                let Some(env) = env.open(st.keyring.as_ref(), &secret_id) else {
                    return Ok(Answer::Refused(xc::Denial::Unusable));
                };
                if others {
                    super::relay_usage::open(&st.write, &lease_id, &secret_id, &credential_id)
                        .await?;
                }
                record_lease_credential(&st.write, agent_id, &lease_id, &credential_id).await;
                // 상한에 닿은 키 대신 고른 키다(값 사슬을 지났다) — 그 스레드에 한 줄 남긴다. 실패해도 답은 그대로다.
                if let Some(from) = capped.first() {
                    let over = cred_line::Over {
                        from: from.clone(),
                        to: credential_id.clone(),
                        reason: cred_limit::Limit::KeyCap,
                    };
                    cred_line::announce(agent_id, &lease_id, &channel, &root, &over).await;
                }
                // KB3 — 이 키의 오늘 쓴 양을 상한과 견준 그림자 한 줄. 기록만 한다(꺼져 있거나 `on` 이거나 상한이 없으면 아무것도 안 한다) — 답은 그대로다.
                super::key_budget::turn_key(super::key_budget::Turn {
                    lease_id: &lease_id,
                    agent_id,
                    channel_id: &channel,
                    thread_root_id: &root,
                    credential_id: &credential_id,
                    others,
                });
                Answer::CredentialKey {
                    credential_id,
                    secret_id,
                    base_url,
                    model,
                    env,
                    reveal: zeroize::Zeroizing::new(reveal_body(
                        &secret.id,
                        &secret.name,
                        &secret.kind,
                        secret.filename.as_deref(),
                        version,
                        value.as_bytes(),
                    )),
                }
            }
        });
    }
}

/// 두 POST 길의 앞머리 — 몸을 읽고 오퍼레이터를 거친 에이전트인지 본다. 돌려주는 것은 (에이전트, 오퍼레이터, 몸).
#[allow(clippy::result_large_err)]
pub(crate) async fn through_operator_json(
    req: Request,
) -> Result<(String, String, Value), Response> {
    let (mut parts, body) = req.into_parts();
    let bytes = match axum::body::to_bytes(body, crate::write::BODY_LIMIT).await {
        Ok(b) => b,
        Err(_) => {
            return Err(json_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                "fst_err_ctp_body_too_large",
                "Request body is too large",
            ));
        }
    };
    let parsed = crate::write::fastify_body(&parts.headers, &bytes)?;
    let RequireAccount(me, auth) = RequireAccount::from_request_parts(&mut parts, &()).await?;
    let op = match (&me.kind[..], auth.operator.as_ref()) {
        ("agent", Some(op)) => op.id.clone(),
        _ => return Err(json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN)),
    };
    let json = match parsed {
        crate::write::Body::Json(v) => v,
        crate::write::Body::None => json!({}),
        crate::write::Body::Text(t) => Value::String(t),
    };
    Ok((me.id.clone(), op, json))
}

fn lease_invalid() -> Response {
    no_store(json_err(
        StatusCode::FORBIDDEN,
        "lease_invalid",
        "exec combo not usable: lease_invalid",
    ))
}

/// 한도 알림이 말한 「그 턴이 무엇으로 돌았나」(순수 결과).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LimitOn {
    /// 서버가 고른 계정 풀 — 이름은 임대 줄의 풀 이름과 대조만 한다.
    Pool(String),
    /// 서버 풀 없이 기기 로그인으로(H12-A) — 임대 줄이 로컬일 때만 표지가 선다.
    Local,
}

/// 한도 알림의 몸에서 임대 밖의 칸(순수) — `reason` 은 `"quota"` 뿐이고 `untilMs` 는 정수(epoch ms). 그 턴이 무엇으로
/// 돌았는지는 **둘 중 정확히 하나**다: `pool`(러너가 그 턴에 실제로 쓴 풀 이름, 풀 이름 문법) 또는 `local: true`(H12-A —
/// 서버 풀 없이 기기 로그인으로). 자격 줄을 가리키는 칸은 없다 — 있어도 읽지 않는다. 둘 다 줄을 고르지 않고 임대에 적힌
/// 줄과 **대조만** 한다([`super::cred_limit::mark_quota_sql`]·[`super::cred_limit::mark_local_quota_sql`]).
/// 둘 다 없거나 둘 다 있으면 거절이다 — 무엇으로 돌았는지 모르는 알림은 적지 않는다.
pub fn parse_limit(v: &Value) -> Option<(i64, LimitOn)> {
    let o = v.as_object()?;
    if o.get("reason")?.as_str()? != super::cred_limit::Limit::Quota.tag() {
        return None;
    }
    let on = match (o.get("pool"), o.get("local")) {
        (Some(p), None) => {
            let pool = p.as_str()?;
            if !super::exec_credential::pool_name_ok(pool) {
                return None;
            }
            LimitOn::Pool(pool.to_owned())
        }
        (None, Some(Value::Bool(true))) => LimitOn::Local,
        _ => return None,
    };
    Some((o.get("untilMs")?.as_i64()?, on))
}

/// `POST /agent/exec-combo/credential/limit` `{leaseId, token, reason: "quota", untilMs, pool | local: true}` → `{ok: true, marked}`.
///
/// 러너가 「이 턴이 쓴 구독(풀) 줄이 `untilMs` 까지 한도다」고 알린다. 인증은 턴 답 길과 같다(오퍼레이터를 거친 에이전트 +
/// 살아 있는 임대). 표지는 **그 임대에 적힌 줄**(`secret_turn_lease.credential_id` — 턴 답이나 임대 발급 때 서버가 적는다)에만 선다 — 풀 줄이고 그 기기
/// 것이고 그 줄의 풀 이름이 `pool`(러너가 실제로 쓴 풀)과 같을 때만. `local: true` 면 그 줄이 로컬(기기 없는 로컬 또는
/// 그 임대 기기의 로그인 줄)일 때만 (줄, 임대 기기)에 선다(H12-A). 지난 때는 400 이고 24시간 뒤보다 늦은 때는 자른다. 단계 고르기가 `on` 이 아니면 적지 않는다(`marked: false`).
pub async fn limit(State(st): State<Arc<AgentSecretRevealState>>, req: Request) -> Response {
    let (me, op, json) = match through_operator_json(req).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let bad = |m: &str| json_err(StatusCode::BAD_REQUEST, "bad_request", m);
    let Some((lease_id, token)) = parse_body(&json) else {
        return bad("leaseId and token are required");
    };
    let Some((until_ms, on)) = parse_limit(&json) else {
        return bad(
            "reason must be \"quota\", untilMs an integer and exactly one of pool (a pool name) or local: true",
        );
    };
    let now_ms = super::msg_post::now_ms();
    let now = super::msg_post::iso_ms(now_ms);
    let lease = match read_lease(&st, &me, &op, &lease_id, &token, &now).await {
        Err(e) => return internal(e),
        Ok(None) => return lease_invalid(),
        Ok(Some(l)) => l,
    };
    let Some(until_ms) = super::cred_limit::quota_until(now_ms, until_ms) else {
        return no_store(bad("untilMs must be in the future"));
    };
    let ran_on = match &on {
        LimitOn::Pool(name) => super::cred_limit::RanOn::Pool(name),
        LimitOn::Local => super::cred_limit::RanOn::Local,
    };
    match super::cred_limit::report_quota(&st.write, &lease.id, ran_on, until_ms).await {
        Err(e) => internal(e),
        Ok(marked) => no_store(json_ok(json!({"ok": true, "marked": marked}).to_string())),
    }
}

/// `POST /agent/exec-combo/credential`.
pub async fn credential(State(st): State<Arc<AgentSecretRevealState>>, req: Request) -> Response {
    let (me, op, json) = match through_operator_json(req).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    if st.keyring.is_none() {
        return super::secret_writes::disabled(st.mismatch);
    }
    let Some((lease_id, token)) = parse_body(&json) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "leaseId and token are required",
        );
    };
    use super::relay_others as ro;
    let gate = if let Some(mode) = ro::mode(&me) {
        match ro::gate(&st.write, mode, &me, &op, &lease_id, &json).await {
            Err(e) => return internal(e),
            Ok(ro::Gate::Refuse) => return denied_code(ro::CODE),
            Ok(g) => g,
        }
    } else {
        ro::Gate::Plain
    };
    let asker = gate.asker();
    match turn_credential_for(&st, &me, &op, &lease_id, &token, asker).await {
        Err(e) => internal(e),
        Ok(Answer::LeaseInvalid) => lease_invalid(),
        Ok(Answer::Secret(d)) => no_store(json_err(
            d.status(),
            d.code(),
            &format!("secret not revealed: {}", d.code()),
        )),
        Ok(Answer::Chosen(c)) => match ro::device_key_refused(&gate, &c) {
            Some(code) => denied_code(code),
            None => no_store(json_ok(ro::mark(&gate, None, xc::kind_body(&c)))),
        },
        Ok(Answer::KeyOwnerOnly) => denied_code(ro::KEY_CODE),
        Ok(Answer::Refused(d)) => denied_code(d.code()),
        Ok(Answer::KeyCap) => denied_code(super::key_budget::KEY_CAP_CODE),
        Ok(Answer::CredentialKey {
            credential_id,
            secret_id,
            base_url,
            model,
            env,
            reveal,
        }) => {
            // 남은 양을 못 읽으면 값을 내주지 않는다(소유자가 시킨 턴은 읽지 않는다).
            let left = if asker == Asker::Others {
                match super::relay_usage::left_on_open(
                    &st.write,
                    &lease_id,
                    &secret_id,
                    &credential_id,
                )
                .await
                {
                    Ok(n) => n,
                    Err(e) => return internal(e),
                }
            } else {
                None
            };
            no_store(json_ok(ro::mark(
                &gate,
                left,
                xc::key_body(&credential_id, &base_url, model.as_deref(), &env, &reveal)
                    .as_str()
                    .to_owned(),
            )))
        }
    }
}

/// 자격 고르기가 꺼진 서버의 `POST /agent/exec-combo/credential`. 길이 없는 것과 같은 404 다 — 다만
/// [`super::relay_others`] 가 켜진 에이전트의 턴이 소유자가 시킨 것이 아니면 503(`refuse` 면 403)이다(오퍼레이터는 404 만 로컬로 읽는다).
pub async fn credential_off(
    State(st): State<Arc<AgentSecretRevealState>>,
    req: Request,
) -> Response {
    use super::relay_others as ro;
    let gone = || {
        no_store(json_err(
            StatusCode::NOT_FOUND,
            "not_found",
            "exec credential resolve is off",
        ))
    };
    let (me, op, json) = match through_operator_json(req).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let Some(mode) = ro::mode(&me) else {
        return gone();
    };
    let Some((lease_id, _)) = parse_body(&json) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "leaseId and token are required",
        );
    };
    match ro::gate(&st.write, mode, &me, &op, &lease_id, &json).await {
        Err(e) => internal(e),
        Ok(ro::Gate::Plain) => gone(),
        Ok(ro::Gate::NoKey) => denied_code(ro::KEY_CODE),
        Ok(_) => no_store(json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            ro::CODE,
            "exec credential resolve is off",
        )),
    }
}

/// 자격 고르기가 꺼진 서버가 붙이는 길 하나.
pub fn table_off() -> crate::route_table::Table<Arc<AgentSecretRevealState>> {
    crate::route_table::Table::new().post("/agent/exec-combo/credential", credential_off)
}

/// 네 길 — `agent_secret_reveal::routes` 가 같은 상태·같은 층(auth·cors)으로 붙인다.
pub fn table() -> crate::route_table::Table<Arc<AgentSecretRevealState>> {
    crate::route_table::Table::new()
        .get("/agent/exec-combo", startup)
        .post("/agent/exec-combo/credential", credential)
        .post("/agent/exec-combo/credential/limit", limit)
        .post(super::relay_usage::PATH, super::relay_usage::receive)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 이 기기에 그 단계 줄이 없는 기다림의 기동 답은 줄 없는 로컬이다 — 몸에 풀 이름·줄 id 가 없다(`NONE_BODY` 와 같은 꼴).
    #[test]
    fn wait_off_device_answers_local_without_a_line() {
        let c = wait_off_device_answer();
        assert_eq!(c.id(), None);
        let body: Value =
            serde_json::from_str(&xc::kind_body_with_harness(&c, None)).expect("json");
        assert_eq!(body["kind"], "none");
        assert!(body["accountPool"].is_null());
        assert!(body["credentialId"].is_null());
        assert_eq!(STARTUP_PICK_TIER_WAIT, "tier_wait");
    }

    #[test]
    fn body_takes_only_the_lease() {
        const LEASE: &str = "11111111-1111-4111-8111-111111111111";
        let extra = json!({
            "leaseId": LEASE, "token": "t", "secretId": "x", "comboId": "y",
            "threadRootId": "z", "baseUrl": "https://evil.example.com", "name": "gh-token"
        });
        assert_eq!(parse_body(&extra), Some((LEASE.to_owned(), "t".to_owned())));
        assert!(parse_body(&json!({"leaseId": "nope", "token": "t"})).is_none());
        assert!(parse_body(&json!({"leaseId": LEASE, "token": ""})).is_none());
        assert!(parse_body(&json!({"leaseId": LEASE})).is_none());
        assert!(parse_body(&json!([])).is_none());
    }

    #[test]
    fn limit_body_takes_quota_an_integer_time_and_a_pool_name_only() {
        let ok = json!({"reason": "quota", "untilMs": 1_800_000_000_000_i64, "pool": "main-2", "credentialId": "x"});
        assert_eq!(
            parse_limit(&ok),
            Some((1_800_000_000_000, LimitOn::Pool("main-2".to_owned())))
        );
        // H12-A — 서버 풀 없이 돈 턴은 `local: true`(풀 이름 없이).
        let local = json!({"reason": "quota", "untilMs": 1_800_000_000_000_i64, "local": true});
        assert_eq!(
            parse_limit(&local),
            Some((1_800_000_000_000, LimitOn::Local))
        );
        for bad in [
            json!({"pool": "main", "reason": "key_cap", "untilMs": 1}),
            json!({"pool": "main", "reason": "QUOTA", "untilMs": 1}),
            json!({"pool": "main", "reason": "", "untilMs": 1}),
            json!({"pool": "main", "untilMs": 1}),
            json!({"pool": "main", "reason": "quota"}),
            json!({"pool": "main", "reason": "quota", "untilMs": "1"}),
            json!({"pool": "main", "reason": "quota", "untilMs": 1.5}),
            json!({"pool": "main", "reason": "quota", "untilMs": null}),
            json!({"pool": "main", "reason": "quota", "untilMs": 18446744073709551615_u64}),
            // 풀 이름이 없거나 문법 밖이면 거절 — 이름 없는 알림은 적지 않는다.
            json!({"reason": "quota", "untilMs": 1}),
            json!({"pool": "", "reason": "quota", "untilMs": 1}),
            json!({"pool": "Main", "reason": "quota", "untilMs": 1}),
            json!({"pool": "a/b", "reason": "quota", "untilMs": 1}),
            json!({"pool": 1, "reason": "quota", "untilMs": 1}),
            // 둘 다 있거나 local 이 참이 아니면 거절 — 무엇으로 돌았는지 하나로 말해야 한다.
            json!({"pool": "main", "local": true, "reason": "quota", "untilMs": 1}),
            json!({"local": false, "reason": "quota", "untilMs": 1}),
            json!({"local": "true", "reason": "quota", "untilMs": 1}),
            json!({"local": null, "reason": "quota", "untilMs": 1}),
            json!("quota"),
        ] {
            assert_eq!(parse_limit(&bad), None, "{bad}");
        }
    }
}
