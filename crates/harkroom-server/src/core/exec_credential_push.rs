//! 구독 풀이 바뀌면 곧바로 기기에 알린다 — 실행 줄에 풀을 넣거나 뺐을 때, 기기에 풀이 새로 생겼을 때.
//!
//! 기기는 정의의 `linePools`(그 기기에 있는, 이 에이전트의 풀)로 로컬 설정에 없는 에이전트를 받을지 정한다. 정의는 원래 재접속·배정·
//! [다시 시작] 때만 갔으므로, 풀을 넣어도 셋 중 하나가 있을 때까지 기기는 몰랐다. 여기서는 **이미 배정됐거나 더한 기기에** 지금
//! 정의를 다시 보낼 뿐이다. 도는 기기를 새로 정하거나 부여를 바꾸지 않는다. 로그에 풀 이름을 적지 않는다.
use super::agent_disable::{read_tx, spawn_push_lines, with_retry};
use super::device_allow::line_pools_ready;
use sqlx::PgPool;

const IS_POOL_SQL: &str =
    "select exists (select 1 from exec_credential where id = $1::uuid and kind = 'pool')";

/// 이 풀 줄들(`$1`)을 목록에 둔 에이전트.
const AGENTS_SQL: &str = "select distinct a.agent_id::text from agent_exec_credential a \
       join exec_credential c on c.id = a.credential_id and c.kind = 'pool' \
      where a.credential_id = any($1::uuid[]) order by 1";

/// [`AGENTS_SQL`] 의 모든 줄 판 — 도는 기기를 줄에서 정할 때.
const AGENTS_ANY_SQL: &str = "select distinct agent_id::text from agent_exec_credential \
      where credential_id = any($1::uuid[]) order by 1";

/// 이 기기(`$1`)에 있는 것으로 적힌 줄.
const PRESENT_SQL: &str =
    "select credential_id::text from credential_presence where operator_id = $1::uuid";

/// [`PRESENT_SQL`] 가운데 로그인이 살아 있는 것 — 도는 기기를 줄에서 정할 때는 로그인이 풀리거나 돌아온 것도 바뀐 것이다.
const AWAKE_SQL: &str = "select credential_id::text from credential_presence \
      where operator_id = $1::uuid and coalesce(usable, 1) > 0";

fn log(what: &str, e: &sqlx::Error) {
    eprintln!(
        "core: pool line {what} failed ({})",
        crate::db_trace::kind(e)
    );
}

/// 정의가 바뀔 수 있나 — 풀 목록을 달 수 있거나, 도는 기기를 줄에서 정하거나.
fn matters() -> bool {
    line_pools_ready() || super::run_device::on()
}

/// 풀이 아닌 줄(키·로그인)이나 기기 칸이 바뀐 뒤 — 도는 기기를 줄에서 정할 때만 뜻이 있다. 꺼져 있으면 아무것도 안 한다.
pub(super) fn agents_changed(pool: &PgPool, agents: Vec<String>) {
    if super::run_device::on() && !agents.is_empty() {
        spawn_push_lines(pool, agents, None);
    }
}

/// 한 에이전트의 목록에 줄을 넣거나 뺀 뒤. 풀 줄이 아니면 아무것도 보내지 않는다(도는 기기를 줄에서 정하면 어느 줄이든 보낸다).
pub(super) fn line_changed(pool: &PgPool, agent: &str, credential: &str) {
    if super::run_device::on() {
        return agents_changed(pool, vec![agent.to_owned()]);
    }
    if !line_pools_ready() {
        return;
    }
    let (pool, agent, credential) = (pool.clone(), agent.to_owned(), credential.to_owned());
    tokio::spawn(crate::db_trace::scope(
        crate::db_trace::work_name(),
        async move {
            // 멈춘 읽기는 시한에 끊고 다시 읽는다 — 끊지 않으면 다시 할 차례도 오지 않는다.
            let is_pool = with_retry(|| async {
                let mut tx = read_tx(&pool).await?;
                let out = sqlx::query_scalar::<_, bool>(IS_POOL_SQL)
                    .bind(&credential)
                    .fetch_one(&mut *tx)
                    .await?;
                tx.commit().await?;
                Ok(out)
            });
            match is_pool.await {
                Ok(true) => spawn_push_lines(&pool, vec![agent], None),
                Ok(false) => {}
                Err(e) => log("read", &e),
            }
        },
    ));
}

/// 이 풀 줄들을 목록에 둔 에이전트 — 줄을 지우기 **전에** 읽는다(지우면 목록에서도 빠진다). 못 읽으면 빈 목록.
pub(super) async fn agents_of(pool: &PgPool, credentials: &[String]) -> Vec<String> {
    if !matters() || credentials.is_empty() {
        return vec![];
    }
    sqlx::query_scalar(if super::run_device::on() {
        AGENTS_ANY_SQL
    } else {
        AGENTS_SQL
    })
    .bind(credentials)
    .fetch_all(pool)
    .await
    .unwrap_or_else(|e| {
        log("agent read", &e);
        vec![]
    })
}

/// 이 기기에 있는 것으로 적힌 줄. 못 읽으면 `None`.
pub(super) async fn present(pool: &PgPool, operator: &str) -> Option<Vec<String>> {
    if !matters() || !super::msg_read::is_uuid(operator) {
        return None;
    }
    sqlx::query_scalar(if super::run_device::on() {
        AWAKE_SQL
    } else {
        PRESENT_SQL
    })
    .bind(operator)
    .fetch_all(pool)
    .await
    .inspect_err(|e| log("presence read", e))
    .ok()
}

/// 기기의 풀 보고를 적은 뒤 — `before`(적기 전 [`present`])에 없던 풀이 생겼으면 그 풀을 쓰는 에이전트의 정의를 그 기기에 다시 보낸다.
/// 도는 기기를 줄에서 정하면 없어진 것(로그인이 모두 풀린 풀)도 본다 — 그 기기에서 거둬야 한다.
pub(super) async fn appeared(pool: &PgPool, operator: &str, before: Option<Vec<String>>) {
    let (Some(before), Some(now)) = (before, present(pool, operator).await) else {
        return;
    };
    let mut new: Vec<String> = now
        .iter()
        .filter(|c| !before.contains(c))
        .cloned()
        .collect();
    if super::run_device::on() {
        new.extend(before.into_iter().filter(|c| !now.contains(c)));
    }
    let agents = agents_of(pool, &new).await;
    if !agents.is_empty() {
        spawn_push_lines(pool, agents, Some(operator.to_owned()));
    }
}
