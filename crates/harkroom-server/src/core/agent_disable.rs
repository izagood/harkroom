//! 사용 중지·지우기·다시 켜기의 뒷일 — `PATCH /accounts/agents/{id}` 의 `disabled` 나 `DELETE` 가 커밋된 **뒤에** 부른다.
//! 쉬게 하기(`operator_stop`)와 같은 신호 길을 쓰되 도는 턴을 기다리지 않고 거둔다. 정의를 미는 순서는 [`push_lines`] 한 곳에 있다.
//!
//! 끄거나 지울 때([`withdraw`]) — 커밋·감사와 한 일로 띄워([`detached`]) 요청이 끊겨도 끝까지 돈다:
//! 1. 도는 세션마다 멈춤 신호를 보내고, 그 에이전트가 도는 기기 전부(배정 기기 ∪ 허용 줄이 있는 기기)에 `unassign{drain:false}` 를
//!    보낸다. 꺼진 계정의 요청은 거절되므로(`auth.rs`) 돌던 턴을 마저 끝낼 수 없다 — 그래서 `drain` 이 아니다.
//!    붙어 있지 않은 기기는 다음 hello 때 같은 프레임을 받는다(`operator_assign::resync`). 지우면 배정·허용 줄이 없어지므로
//!    지우는 쪽이 그 기기들을 넘겨 주고, hello 때는 기기가 스스로 알린 에이전트로 가린다.
//! 2. 살아 있는 턴 임대를 끝낸다 — 턴이 쥔 열쇠(비밀·머지)가 만료까지 남지 않게.
//! 3. 일이 걸린 스레드마다 사람의 [중단] 과 같은 정리([`super::turn_settle`])를 한다: 넘겨받은 일은 `canceled` 로 닫혀 넘긴 쪽이
//!    알고, 이 에이전트가 넘긴 일과 예약도 닫힌다.
//! 4. 아직 안 읽은 부름을 닫는다.
//!
//! 켤 때([`enabled`]): 꺼져 있던 사이 쌓인 부름을 닫고, 쉬게 해 둔 에이전트가 아니면 정의를 다시 민다. 그래서 다시 켠 에이전트는
//! **새 부름부터** 받는다. 쉬게 하기 표지(`stop_requested_at`)는 어느 쪽도 건드리지 않는다 — 쉬던 에이전트는 켜도 쉰다.
//!
//! 어느 것도 던지지 않는다: 켜고 끄는 일은 이미 커밋됐다. 못 한 것은 종류만 로그에 남긴다.
use super::device_allow::with_line_pools;
use super::operator_assign::{DEFINITION_SQL, held_back, mark_pool};
use super::operator_hub::OperatorHub;
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction};
use std::collections::BTreeMap;
use std::time::Duration;

/// 이 에이전트의 일이 걸린 스레드 — 살아 있는 턴 · 넘겨받은 일 · 넘긴 일 · 예약.
pub const THREADS_SQL: &str = "select distinct x.root::text from ( \
       select l.thread_root_id as root from secret_turn_lease l where l.agent_id = $1::uuid and l.ended_at is null \
       union all \
       select d.thread_root_id from team_delegation_item i join team_delegation d on d.id = i.delegation_id \
        where i.delegate_account_id = $1::uuid and i.outcome is null \
       union all \
       select d.thread_root_id from team_delegation d where d.lead_account_id = $1::uuid and d.notified_at is null \
       union all \
       select coalesce(m.thread_root_id, m.id) from agent_wake w join message m on m.id = w.message_id \
        where w.account_id = $1::uuid and w.fired_at is null and w.canceled_at is null \
     ) x where x.root is not null";

pub const END_LEASES_SQL: &str =
    "update secret_turn_lease set ended_at = now() where agent_id = $1::uuid and ended_at is null";

/// 안 읽은 부름 닫기 — 깨움 행과 inbox 줄 둘 다(어느 쪽이 정본이든 같은 결과).
pub const CLOSE_WAKES_SQL: &str = "update wake set state = 'done', closed_at = now() \
      where account_id = $1::uuid and state in ('pending', 'delivered')";
pub const CLOSE_INBOX_SQL: &str =
    "update inbox set read_at = now() where account_id = $1::uuid and read_at is null";

fn log(what: &str, e: &sqlx::Error) {
    eprintln!(
        "core: agent disable {what} failed: {}",
        crate::db_trace::kind(e)
    );
}

pub fn unassign_frame(agent: &str) -> Value {
    json!({ "type": "unassign", "agentId": agent, "drain": false })
}

/// 거둘 기기 — 배정 기기와 허용 줄이 있는 기기 전부(유효한지는 보지 않는다. 거두기는 넓어도 해가 없다).
async fn devices(pool: &PgPool, agent: &str) -> Vec<String> {
    let mut out = super::gate_shadow::devices_for(pool, agent)
        .await
        .unwrap_or_else(|e| {
            log("device read", &e);
            vec![]
        });
    match super::gate_shadow::allowed_devices(agent).await {
        Ok(more) => {
            for d in more {
                if !out.contains(&d) {
                    out.push(d);
                }
            }
        }
        Err(e) => log("allowed-device read", &e),
    }
    out
}

async fn close_calls(write: &PgPool, agent: &str) {
    for sql in [CLOSE_WAKES_SQL, CLOSE_INBOX_SQL] {
        if let Err(e) = sqlx::query(sql).bind(agent).execute(write).await {
            log("call close", &e);
        }
    }
}

/// 이 중 꺼진(지운 것도 꺼진 것이다) 에이전트.
const OFF_AMONG_SQL: &str = "select id::text from account \
      where id = any($1::uuid[]) and kind = 'agent' and disabled_at is not null order by id";

pub(super) async fn off_among(pool: &PgPool, ids: &[String]) -> sqlx::Result<Vec<String>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(OFF_AMONG_SQL)
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// 이 중 쉬게 해 둔 에이전트. 정의 보내기 차례([`in_order`]) 안에서 읽는다(시한이 있다).
const RESTING_AMONG_SQL: &str = "select account_id::text from agent_config \
      where account_id = any($1::uuid[]) and stop_requested_at is not null";

async fn resting_among(pool: &PgPool, ids: &[String]) -> sqlx::Result<Vec<String>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let mut tx = read_tx(pool).await?;
    let out = sqlx::query_scalar(RESTING_AMONG_SQL)
        .bind(ids)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(out)
}

/// 정의를 보낸 **뒤에** 부른다 — 그 사이 꺼졌으면 같은 기기들에서 거두고 `true`. 이보다 늦게 꺼지면 끄는 쪽의 신호가 뒤에 간다.
pub(super) async fn withdraw_if_off(
    pool: &PgPool,
    hub: &OperatorHub,
    agent: &str,
    devices: &[String],
) -> bool {
    match off_among(pool, &[agent.to_owned()]).await {
        Ok(off) if off.is_empty() => false,
        Ok(_) => {
            for op in devices {
                hub.send(op, &unassign_frame(agent));
            }
            true
        }
        Err(e) => {
            log("state re-read", &e);
            false
        }
    }
}

/// 정의 밀기 — 그 에이전트를 돌릴 수 있는 기기 전부에(`only` 가 있으면 그 기기에만) 지금 정의를 보낸다. 배정·다시 켜기·되돌리기·기기 더하기와,
/// 실행 줄의 계정 풀이나 MCP 켬·끔이 바뀐 뒤(`linePools`·`mcpServers`)가 모두 이 길이다. 배정도 유효한 허용도 없는 기기에는 가지 않는다.
///
/// 쉬거나 꺼진 에이전트면 밀지 않는다. 받을 기기와 정의는 차례([`in_order`]) 안에서 읽는다 — 차례를 기다리는 사이 빠진 기기에는 보내지 않는다.
/// 보낸 뒤 [`withdraw_if_off`]·[`withdraw_from_removed`] 로 한 번 더 본다.
pub async fn push_lines(
    pool: &PgPool,
    hub: &OperatorHub,
    agent: &str,
    only: Option<&str>,
) -> sqlx::Result<()> {
    super::run_device_notice::check_soon(agent);
    let sent = in_order(async {
        let mut tx = read_tx(pool).await?;
        if held_back(&mut *tx, agent).await? {
            return Ok(vec![]);
        }
        // 다른 풀의 연결을 얻기 전에 이 연결을 돌려준다.
        tx.commit().await?;
        // 배정이 아닌 기기에는 풀 표지를 단다.
        let targets: Vec<(String, bool)> = super::gate_shadow::targets_in_turn(pool, agent)
            .await?
            .into_iter()
            .filter(|(d, _)| only.is_none_or(|o| o.eq_ignore_ascii_case(d)))
            .collect();
        if targets.is_empty() {
            return Ok(vec![]);
        }
        let mut tx = read_tx(pool).await?;
        let def: Option<String> = sqlx::query_scalar(DEFINITION_SQL)
            .bind(agent)
            .fetch_optional(&mut *tx)
            .await?;
        tx.commit().await?;
        let Some(def) = def.and_then(|d| serde_json::from_str::<Value>(&d).ok()) else {
            return Ok(vec![]);
        };
        let mut out = Vec::with_capacity(targets.len());
        for (op, extra) in targets {
            let def = with_line_pools(mark_pool(def.clone(), extra), agent, &op).await?;
            out.push((op, def));
        }
        // 다 읽은 뒤 기다림 없이 보낸다 — 시간 상한에 걸리면 하나도 안 나간 것이다.
        for (op, def) in &out {
            hub.send(op, &assign_frame(agent, def));
        }
        Ok(out.into_iter().map(|(op, _)| op).collect::<Vec<_>>())
    })
    .await?;
    // 도는 기기를 줄에서 정하면 셈에서 빠진 기기도 여기서 거둔다 — 줄·풀·로그인이 바뀐 뒤가 모두 이 길로 온다.
    let mut seen = super::run_device::reach_now(agent)
        .await?
        .unwrap_or_default();
    seen.retain(|d| only.is_none_or(|o| o.eq_ignore_ascii_case(d)) && !sent.contains(d));
    seen.extend(sent.iter().cloned());
    if !seen.is_empty() && !withdraw_if_off(pool, hub, agent, &sent).await {
        withdraw_from_removed(pool, hub, agent, &seen).await;
    }
    Ok(())
}

pub(super) fn assign_frame(agent: &str, definition: &Value) -> Value {
    json!({ "type": "assign", "agentId": agent, "definition": definition })
}

/// 에이전트마다 [`push_lines`] — 기다리지 않는 일로 띄운다. 부르는 쪽은 쓰기를 커밋한 **바로 뒤에**(사이에 기다림 없이) 부른다:
/// 요청이 끊겨도 보내기는 끝까지 간다. 커밋을 기다리는 중에 끊기는 것까지 막으려면 커밋과 함께 [`detached`] 로 감싼다.
/// 못 보내면 조금 뒤 다시 해 본다([`with_retry`]). 끝내 실패하면 로그 한 줄 — 다음 재접속이 다시 보낸다.
pub(super) fn spawn_push_lines(pool: &PgPool, agents: Vec<String>, only: Option<String>) {
    let Some(hub) = super::operator_hub::process_hub() else {
        return;
    };
    let pool = pool.clone();
    tokio::spawn(crate::db_trace::scope(
        crate::db_trace::work_name(),
        async move {
            for a in agents {
                if let Err(e) = with_retry(|| push_lines(&pool, &hub, &a, only.as_deref())).await {
                    log("line push", &e);
                }
            }
        },
    ));
}

/// 정의 읽기와 보내기, 빠진 기기 다시 거두기([`withdraw_from_removed`])를 한 번에 하나씩 — 잇단 두 변경에서 먼저 읽은 옛 정의가 새 정의보다 늦게 나가지 않게.
/// 정의를 보내는 길(여기·재접속·재시작)은 모두 이것으로 읽기부터 보내기까지를 감싼다.
///
/// 쥔 채로는 [`PUSH_LIMIT`] 까지만 있는다: 멈춘 쿼리 하나가 모든 정의 보내기를 세우지 않게. 넘으면 `job` 을 버리고 오류로 끝난다.
/// 버려도 DB 에서 돌던 문장은 남으므로, `job` 의 읽기는 [`read_tx`] 로 연다.
/// `job` 은 다 읽은 뒤 기다림 없이 보내야 한다 — 그래야 버려진 것이 「하나도 안 보냄」이다. 안에서 이 함수를 다시 부르면 멈춘다.
pub(super) async fn in_order<T>(job: impl Future<Output = sqlx::Result<T>>) -> sqlx::Result<T> {
    let _order = PUSH_ORDER.lock().await;
    tokio::time::timeout(PUSH_LIMIT, job)
        .await
        .unwrap_or_else(|_| Err(sqlx::Error::Io(std::io::ErrorKind::TimedOut.into())))
}

static PUSH_ORDER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 정의 보내기 한 차례가 [`PUSH_ORDER`] 를 쥘 수 있는 시간. 평소에는 짧은 읽기 몇 번이다.
const PUSH_LIMIT: Duration = Duration::from_secs(10);

/// 차례 안의 읽기를 여는 말. 문장 하나의 시한이 [`PUSH_LIMIT`] 보다 짧아, 멈춘 읽기는 DB 가 먼저 끊고 연결이 풀로 돌아온다.
const READ_BEGIN: &str = "begin; set local statement_timeout = '5s'";

/// 차례([`in_order`]) 안에서 읽을 트랜잭션 — 시한은 이 트랜잭션에만 걸린다. 다른 풀에서 읽기 전에 닫는다(연결을 둘 쥐지 않게).
pub(super) async fn read_tx(pool: &PgPool) -> sqlx::Result<Transaction<'static, Postgres>> {
    pool.begin_with(READ_BEGIN).await
}

/// 요청 밖에서 보내는 일이 실패했을 때 다시 해 보는 간격 — 그 뒤에는 다음 재접속이 다시 보낸다.
const PUSH_RETRY: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(10)];

/// `job` 을 [`PUSH_RETRY`] 만큼 다시 해 본다. 차례는 다시 할 때마다 새로 선다 — 쉬는 동안 다른 보내기가 지나간다.
pub(super) async fn with_retry<T, F: Future<Output = sqlx::Result<T>>>(
    job: impl Fn() -> F,
) -> sqlx::Result<T> {
    match job().await {
        Ok(v) => Ok(v),
        Err(e) => retry_after(e, job).await,
    }
}

/// `job` 을 한 번 해 보고, 실패하면 부른 쪽을 세우지 않게 따로 띄워 다시 해 본다([`retry_after`]). 끝내 안 되면 로그 한 줄이다.
/// `job` 은 다시 할 때마다 지금 값을 읽어야 한다 — 그 사이 바뀐 것을 옛 값으로 덮지 않게.
pub(super) async fn now_or_later<F: Future<Output = sqlx::Result<()>> + Send + 'static>(
    what: &'static str,
    job: impl Fn() -> F + Send + Sync + 'static,
) {
    let Err(failed) = job().await else {
        return;
    };
    log(what, &failed);
    tokio::spawn(crate::db_trace::scope(
        crate::db_trace::work_name(),
        async move {
            if let Err(e) = retry_after(failed, job).await {
                log(what, &e);
            }
        },
    ));
}

/// `job` 이 `failed` 로 한 번 실패한 뒤 — [`PUSH_RETRY`] 만큼 쉬며 다시 해 본다. 끝내 안 되면 마지막 오류다.
async fn retry_after<T, F: Future<Output = sqlx::Result<T>>>(
    mut failed: sqlx::Error,
    job: impl Fn() -> F,
) -> sqlx::Result<T> {
    for wait in PUSH_RETRY {
        tokio::time::sleep(wait).await;
        match job().await {
            Ok(v) => return Ok(v),
            Err(e) => failed = e,
        }
    }
    Err(failed)
}

/// 정의를 보낸 **뒤에** 부른다 — 대상을 읽고 보내는 사이에 빠진 기기가 있으면 다시 거둔다. 빼는 쪽의 `unassign` 이 우리 `assign` 보다
/// 먼저 나갔으면 그 기기는 뺀 에이전트를 도로 받은 채 남는다. 이보다 늦게 빠지면 빼는 쪽의 신호가 뒤에 간다.
/// 그 사이 쉬게 한 에이전트는 어느 기기에서도 돌지 않으므로 모두 거둔다.
///
/// 읽기와 보내기를 [`in_order`] 안에서 한다: 그 사이 도로 넣은 기기에는 넣은 쪽의 `assign` 이 이 `unassign` 뒤에 간다.
/// 거둔 기기를 돌려준다. 다시 읽지 못하면 빈 목록을 주고, 부른 쪽을 세우지 않게 따로 띄워 다시 해 본다([`retry_after`]).
pub(super) async fn withdraw_from_removed(
    pool: &PgPool,
    hub: &OperatorHub,
    agent: &str,
    devices: &[String],
) -> Vec<String> {
    let failed = match withdraw_removed_once(pool, hub, agent, devices).await {
        Ok(gone) => return gone,
        Err(e) => e,
    };
    log("device re-read", &failed);
    let (pool, hub) = (pool.clone(), hub.clone());
    let (agent, devices) = (agent.to_owned(), devices.to_vec());
    tokio::spawn(crate::db_trace::scope(
        crate::db_trace::work_name(),
        async move {
            let again = || withdraw_removed_once(&pool, &hub, &agent, &devices);
            if let Err(e) = retry_after(failed, again).await {
                log("device re-read retry", &e);
            }
        },
    ));
    vec![]
}

/// `devices` 가운데 지금 이 에이전트를 돌릴 수 없는 기기에서 거둔다. 언제 다시 해도 된다 — 그때의 기기와 쉬는지를 읽는다.
async fn withdraw_removed_once(
    pool: &PgPool,
    hub: &OperatorHub,
    agent: &str,
    devices: &[String],
) -> sqlx::Result<Vec<String>> {
    in_order(async {
        let now = if resting_among(pool, &[agent.to_owned()]).await?.is_empty() {
            super::gate_shadow::targets_in_turn(pool, agent).await?
        } else {
            vec![]
        };
        let gone: Vec<String> = devices
            .iter()
            .filter(|d| !now.iter().any(|(n, _)| n == *d))
            .cloned()
            .collect();
        for op in &gone {
            hub.send(op, &super::device_allow::withdraw_frame(agent));
        }
        Ok(gone)
    })
    .await
}

/// 책임자가 `former` 에서 바뀐 것을 커밋한 뒤 — 옛 책임자의 기기에서 거두고([`withdraw_former_once`]) 새로 셈한 기기에 정의를 보낸다.
/// 도는 기기를 줄에서 정할 때만 한다. 요청 밖에서 돌고, 거두기는 될 때까지 다시 한다([`until_ok`]).
/// 앞 변경의 일이 아직 끝나지 않았으면 그 몫까지 이어받는다 — 다시 하는 일은 에이전트마다 하나다([`OwnerMoves`]).
pub(super) fn spawn_owner_changed(pool: &PgPool, agent: String, former: Option<String>) {
    let Some(hub) = super::operator_hub::process_hub().filter(|_| super::run_device::on()) else {
        return;
    };
    let pool = pool.clone();
    let turn = OWNER_MOVES.add(&agent, former);
    tokio::spawn(crate::db_trace::scope(
        crate::db_trace::work_name(),
        async move {
            until_ok("former owner withdraw", || async {
                match OWNER_MOVES.formers(&agent, turn) {
                    Some(formers) => withdraw_former_once(&pool, &hub, &agent, &formers).await,
                    None => Ok(()),
                }
            })
            .await;
            // 그 사이 또 바뀌었으면 정의도 그 변경의 일이 보낸다.
            if !OWNER_MOVES.finish(&agent, turn) {
                return;
            }
            if let Err(e) = with_retry(|| push_lines(&pool, &hub, &agent, None)).await {
                log("line push", &e);
            }
        },
    ));
}

static OWNER_MOVES: OwnerMoves = OwnerMoves(std::sync::Mutex::new(Moves {
    turn: 0,
    open: BTreeMap::new(),
}));

/// 거두기가 아직 끝나지 않은 책임자 변경. 마지막 변경의 일만 거두고, 앞의 일은 다음에 깰 때 자기 번호가 밀린 것을 보고 끝난다.
struct OwnerMoves(std::sync::Mutex<Moves>);

#[derive(Default)]
struct Moves {
    /// 마지막으로 준 번호.
    turn: u64,
    /// 에이전트 → (마지막 변경의 번호, 거쳐 간 책임자들).
    open: BTreeMap<String, (u64, Vec<String>)>,
}

impl OwnerMoves {
    fn lock(&self) -> std::sync::MutexGuard<'_, Moves> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// 변경 하나를 더하고 그 번호를 준다.
    fn add(&self, agent: &str, former: Option<String>) -> u64 {
        let mut s = self.lock();
        s.turn += 1;
        let turn = s.turn;
        let (last, formers) = s.open.entry(agent.to_owned()).or_default();
        *last = turn;
        formers.extend(former.filter(|f| !formers.contains(f)));
        turn
    }

    /// 거둘 옛 책임자들. 더 새 변경이 이어받았으면 `None`.
    fn formers(&self, agent: &str, turn: u64) -> Option<Vec<String>> {
        let s = self.lock();
        let (last, formers) = s.open.get(agent)?;
        (*last == turn).then(|| formers.clone())
    }

    /// 다 거뒀다 — 잊는다. 더 새 변경이 이어받았으면 그대로 두고 `false`.
    fn finish(&self, agent: &str, turn: u64) -> bool {
        let mut s = self.lock();
        let mine = s.open.get(agent).is_some_and(|(last, _)| *last == turn);
        if mine {
            s.open.remove(agent);
        }
        mine
    }
}

/// 다시 붙은 기기가 돌린다고 알린 에이전트 가운데 책임자가 그 기기의 주인이 아닌 것을 바로 거두고 중계도 끊는다 —
/// 책임자가 바뀔 때 붙어 있지 않던 기기는 [`spawn_owner_changed`] 의 신호를 받지 못했다. 도는 기기를 줄에서 정할 때만 한다.
/// 될 때까지 다시 하되, `conn` 이 지금 연결이 아니면 그만둔다(새 연결은 그 hello 가 다시 본다).
pub(super) async fn withdraw_foreign(hub: &OperatorHub, operator: &str, conn: u64) {
    if !super::run_device::on() {
        return;
    }
    until_ok("foreign agent withdraw", || async {
        if hub.conn_of(operator) != Some(conn) {
            return Ok(());
        }
        let seen = hub.announced_agents(operator);
        // 거의 늘 없다 — 차례는 거둘 것이 있을 때만 선다.
        let found = super::run_device::foreign_among(operator, &seen).await?;
        if found.is_empty() {
            return Ok(());
        }
        in_order(async {
            // 차례를 기다리는 사이 책임자가 되돌아왔을 수 있다.
            for a in super::run_device::foreign_among(operator, &found).await? {
                if hub.send_on(operator, conn, &unassign_frame(&a))
                    && let Some(link) = super::relay_link::process_link()
                {
                    link.cut(operator, &a);
                }
            }
            Ok(())
        })
        .await
    })
    .await;
}

/// 옛 책임자들(`formers`)의 기기와 배정·허용 기기 가운데 지금 돌릴 수 없는 곳에서 거둔다.
/// 지금 책임자의 것이 아닌 기기에서는 도는 턴을 기다리지 않고(`drain:false`) 중계도 끊는다 — 그 기기의 요청은 이미 거절된다.
/// 언제 다시 해도 된다: 그때의 책임자·기기로 판정하고, 보내기와 끊기가 한 차례 안이라 뒤에 가는 `assign` 을 건드리지 않는다.
async fn withdraw_former_once(
    pool: &PgPool,
    hub: &OperatorHub,
    agent: &str,
    formers: &[String],
) -> sqlx::Result<()> {
    in_order(async {
        let mut tx = read_tx(pool).await?;
        let reach: Vec<(String, bool)> = sqlx::query_as(super::run_device::FORMER_SQL)
            .bind(agent)
            .bind(formers)
            .fetch_all(&mut *tx)
            .await?;
        tx.commit().await?;
        let now = if resting_among(pool, &[agent.to_owned()]).await?.is_empty() {
            super::gate_shadow::targets_in_turn(pool, agent).await?
        } else {
            vec![]
        };
        for (op, owners) in &reach {
            if now.iter().any(|(n, _)| n == op) {
                continue;
            }
            if *owners {
                hub.send(op, &super::device_allow::withdraw_frame(agent));
                continue;
            }
            hub.send(op, &unassign_frame(agent));
            if let Some(link) = super::relay_link::process_link() {
                link.cut(op, agent);
            }
        }
        Ok(())
    })
    .await
}

/// [`PUSH_RETRY`] 뒤에도 안 되면 이 간격으로 계속한다.
const KEEP_TRYING: Duration = Duration::from_secs(60);

/// `job` 이 될 때까지 다시 한다. 끝을 두지 않는다 — 붙어 있는 기기는 다음 재접속까지 아무도 다시 거두지 않는다.
/// 서버가 다시 시작하면 이 일도 사라지지만, 그때는 모든 기기가 다시 붙으며 새로 판정받는다.
async fn until_ok<F: Future<Output = sqlx::Result<()>>>(what: &str, job: impl Fn() -> F) {
    let mut waits = PUSH_RETRY.into_iter();
    while let Err(e) = job().await {
        log(what, &e);
        tokio::time::sleep(waits.next().unwrap_or(KEEP_TRYING)).await;
    }
}

/// 재접속 묶음의 끝 — 보낸 것(`sent`) 가운데 그 사이 이 기기에서 빠졌거나 쉬게 된 에이전트를 거두고, 남은 것으로 `assign.synced` 를 보낸다.
/// [`withdraw_from_removed`] 와 같은 까닭으로 [`in_order`] 안에서 한다. 다시 읽지 못하면 둘 다 보내지 않는다(기기는 회수하지 않는다).
/// `conn` 은 정의를 보낸 연결이다 — 그 사이 다시 붙었으면 새 연결에는 보내지 않는다.
pub(super) async fn finish_resync(
    pool: &PgPool,
    hub: &OperatorHub,
    operator: &str,
    conn: u64,
    mut sent: Vec<String>,
) -> sqlx::Result<()> {
    in_order(async {
        let now = super::gate_shadow::still_on(pool, operator, &sent).await?;
        let resting = resting_among(pool, &sent).await?;
        sent.retain(|a| {
            let stays = now.contains(a) && !resting.contains(a);
            if !stays {
                hub.send_on(operator, conn, &super::device_allow::withdraw_frame(a));
            }
            stays
        });
        hub.send_on(
            operator,
            conn,
            &json!({ "type": "assign.synced", "agentIds": sent }),
        );
        Ok(())
    })
    .await
}

/// 커밋과 그 뒷일을 한 일로 따로 띄워 기다린다 — 요청이 끊겨 이 기다림이 버려져도 시작한 일은 끝까지 간다. 일이 죽었으면 `None`.
pub(super) async fn detached<T: Send + 'static>(
    job: impl Future<Output = T> + Send + 'static,
) -> Option<T> {
    // DB 로그의 작업 이름과 직접 연결의 상대(감사에 남는 기기)는 태스크를 넘지 않는다 — 지금 것을 들고 간다.
    let job = crate::direct::carry(job);
    match tokio::spawn(crate::db_trace::scope(crate::db_trace::work_name(), job)).await {
        Ok(v) => Some(v),
        Err(_) => {
            eprintln!("core: agent disable task failed");
            None
        }
    }
}

/// 끄거나 지운 뒤. `by` 는 그 사람의 handle(멈춤 신호에 실린다), `known` 은 부르는 쪽이 이미 아는 기기다.
/// 요청 안에서는 커밋부터 [`detached`] 로 감싸 부른다.
pub async fn withdraw(write: &PgPool, agent: &str, by: &str, known: Vec<String>) {
    if let Some(relay) = super::relay::process_relay() {
        for s in relay.list_sessions(Some(&[agent.to_owned()])) {
            if let Some(sid) = s.get("sessionId").and_then(Value::as_str) {
                relay.cancel_session(sid, by);
            }
        }
    }
    if let Some(hub) = super::operator_hub::process_hub() {
        let mut to = devices(write, agent).await;
        for d in known {
            if !to.contains(&d) {
                to.push(d);
            }
        }
        for op in to {
            hub.send(&op, &unassign_frame(agent));
        }
    }
    let threads: Vec<String> = sqlx::query_scalar(THREADS_SQL)
        .bind(agent)
        .fetch_all(write)
        .await
        .unwrap_or_else(|e| {
            log("thread read", &e);
            vec![]
        });
    if let Err(e) = sqlx::query(END_LEASES_SQL).bind(agent).execute(write).await {
        log("lease end", &e);
    }
    for t in &threads {
        super::turn_settle::settle_canceled_turn(write, t, agent, "").await;
    }
    close_calls(write, agent).await;
}

/// 켠 뒤.
pub async fn enabled(write: &PgPool, agent: &str) {
    close_calls(write, agent).await;
    let Some(hub) = super::operator_hub::process_hub() else {
        return;
    };
    // 못 읽으면 밀지 않는다 — 다음 hello 가 다시 판정한다.
    if let Err(e) = push_lines(write, &hub, agent, None).await {
        log("definition push", &e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn the_last_owner_change_takes_over_the_unfinished_ones() {
        let moves = OwnerMoves(std::sync::Mutex::default());
        let of = |ids: &[&str]| Some(ids.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
        let first = moves.add("a", Some("x".into()));
        let other = moves.add("b", Some("x".into()));
        assert_eq!(moves.formers("a", first), of(&["x"]));
        moves.add("a", None);
        let last = moves.add("a", Some("y".into()));
        // 앞의 일은 그만두고, 마지막 일이 거쳐 간 책임자를 모두 거둔다.
        assert_eq!(moves.formers("a", first), None);
        assert!(!moves.finish("a", first));
        assert_eq!(moves.formers("a", last), of(&["x", "y"]));
        assert!(moves.finish("a", last));
        // 끝나면 잊는다 — 다음 변경은 새 번호로 처음부터 센다. 다른 에이전트는 따로다.
        let next = moves.add("a", Some("z".into()));
        assert_eq!(moves.formers("a", next), of(&["z"]));
        assert_eq!(moves.formers("a", first), None);
        assert_eq!(moves.formers("b", other), of(&["x"]));
    }

    #[tokio::test(start_paused = true)]
    async fn a_failing_withdrawal_is_tried_until_it_works() {
        let (start, tries) = (tokio::time::Instant::now(), Cell::new(0));
        until_ok("test", || async {
            tries.set(tries.get() + 1);
            if tries.get() < 8 {
                return Err(sqlx::Error::PoolTimedOut);
            }
            Ok(())
        })
        .await;
        assert_eq!(tries.get(), 8);
        // 2초 · 10초, 그 뒤로는 1분마다.
        assert_eq!(start.elapsed().as_secs(), 2 + 10 + 60 * 5);
    }
}
