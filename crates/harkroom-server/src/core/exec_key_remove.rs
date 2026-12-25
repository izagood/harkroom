//! 키 넣기 줄 빼기(K2) — 허용 목록에서 뺀 줄이 **「키 넣기」로 만든 줄**(`secret.exec_entered`)이고 더는 어느 에이전트
//! 목록에도 없으면, 같은 tx 로 키 줄 → 키 연결 → 비밀(판·부여는 FK cascade)을 지운다. 안 쓰는 키가 비밀 목록에 쌓이지 않는다.
//!
//! - 옛 키 줄(표지 없음)·풀·로컬 줄은 건드리지 않는다 — 목록에서만 빠진다(지금 동작 그대로).
//! - 다른 에이전트 목록이 그 줄을 쓰고 있으면 목록에서만 뺀다.
//! - 한곳에서 넣은 키(`exec_key_link.kept`, 272)는 마지막 목록에서 빠져도 남는다 — 지우기는 [`super::exec_key_central`] 이 한다.
//! - 비밀 주인이 빼는 사람일 때만 지운다(에이전트 주인 = 비밀 주인이 「키 넣기」의 불변식이다).
//! - 켜는 곳은 `main.rs` — [`KEY_REMOVE_PRIVILEGES`] 가 다 있을 때만. 꺼져 있으면 빼기는 옛 동작(목록에서만)이다.
use sqlx::{Postgres, Transaction};
use std::sync::atomic::{AtomicBool, Ordering};

/// 이 묶음이 더 쓰는 권한 — homelab GRANT 와 같아야 한다. 줄 지우기(`exec_credential` DELETE)는 자격 길이 이미 가진다.
pub const KEY_REMOVE_PRIVILEGES: &[(&str, &str)] = &[
    ("exec_credential", "SELECT"),
    ("exec_credential", "DELETE"),
    ("agent_exec_credential", "SELECT"),
    ("exec_key_link", "SELECT"),
    ("exec_key_link", "DELETE"),
    ("secret.id", "SELECT"),
    ("secret.owner_account_id", "SELECT"),
    ("secret.exec_entered", "SELECT"),
    ("secret", "DELETE"),
];

static ON: AtomicBool = AtomicBool::new(false);

pub fn enable() {
    ON.store(true, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

/// 그 자격 줄에 대한 넣기·빼기를 줄 세운다(tx 끝까지) — 빼면서 지우는 사이 다른 에이전트 목록에 그 줄이 들어가
/// cascade 로 같이 사라지는 틈을 막는다. 에이전트 잠금(`ALLOW_LOCK_SQL`) **뒤에** 잡는다(순서 고정).
pub const CREDENTIAL_LOCK_SQL: &str =
    "select pg_advisory_xact_lock(hashtextextended('exec-cred:' || $1::uuid::text, 0))";

/// 지울 대상인가 — 「키 넣기」 줄이고, 비밀 주인이 빼는 사람(`$1`)이고, 어느 목록에도 안 남았을 때만 (연결 id, 비밀 id).
pub const ORPHAN_SQL: &str = "select k.id::text, s.id::text from exec_credential c \
       join exec_key_link k on k.id = c.key_link_id \
       join secret s on s.id = k.secret_id \
      where c.id = $2::uuid and c.kind = 'key' and s.exec_entered and s.owner_account_id = $1::uuid \
        and not k.kept \
        and not exists (select 1 from agent_exec_credential a where a.credential_id = c.id)";

/// ① 키 줄 — 연결이 줄을 `restrict` 로 붙들고 있어 줄부터 지운다.
pub const LINE_DELETE_SQL: &str =
    "delete from exec_credential where id = $1::uuid and kind = 'key' and key_link_id = $2::uuid";
/// ② 키 연결 — 그 비밀을 가리키는 것만.
pub const LINK_DELETE_SQL: &str =
    "delete from exec_key_link where id = $1::uuid and secret_id = $2::uuid";
/// ③ 비밀 — 표지 있고 주인이 빼는 사람(`$2`)인 것만. 판·부여는 FK cascade 다.
pub const SECRET_DELETE_SQL: &str =
    "delete from secret where id = $1::uuid and owner_account_id = $2::uuid and exec_entered";

/// 목록에서 뺀 **뒤**, 같은 tx 에서 부른다. 지웠으면 `true`. 꺼져 있거나 대상이 아니면 아무것도 안 하고 `false`.
/// 세 문장 중 하나라도 0줄이면 오류로 끝낸다 — tx 가 되돌려져 목록 빼기도 남지 않는다(반쪽 지움 없음).
pub async fn drop_if_orphan(
    tx: &mut Transaction<'_, Postgres>,
    actor: &str,
    credential_id: &str,
) -> Result<bool, sqlx::Error> {
    if !enabled() {
        return Ok(false);
    }
    let Some((link_id, secret_id)) = sqlx::query_as::<_, (String, String)>(ORPHAN_SQL)
        .bind(actor)
        .bind(credential_id)
        .fetch_optional(&mut **tx)
        .await?
    else {
        return Ok(false);
    };
    super::use_grant_revoke::drop_secret(tx, &secret_id).await?;
    for (sql, a, b) in [
        (LINE_DELETE_SQL, credential_id, link_id.as_str()),
        (LINK_DELETE_SQL, link_id.as_str(), secret_id.as_str()),
        (SECRET_DELETE_SQL, secret_id.as_str(), actor),
    ] {
        let n = sqlx::query(sql)
            .bind(a)
            .bind(b)
            .execute(&mut **tx)
            .await?
            .rows_affected();
        if n != 1 {
            return Err(sqlx::Error::RowNotFound);
        }
    }
    Ok(true)
}

/// 에이전트 지우기(K2c)가 더 쓰는 권한 — [`KEY_REMOVE_PRIVILEGES`] 에 더해 이것까지 있어야 켜진다.
pub const AGENT_DROP_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_exec_credential", "DELETE"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
];

static AGENT_ON: AtomicBool = AtomicBool::new(false);

pub fn enable_agent_drop() {
    AGENT_ON.store(true, Ordering::Relaxed);
}

pub fn agent_drop_enabled() -> bool {
    enabled() && AGENT_ON.load(Ordering::Relaxed)
}

/// 목록 잠금 — `exec_credential::ALLOW_LOCK_SQL` 과 같은 키다(넣기·빼기와 줄 선다).
const AGENT_LOCK_SQL: &str =
    "select pg_advisory_xact_lock(hashtextextended('exec-allow:' || $1::uuid::text, 0))";

const AGENT_OWNER_SQL: &str =
    "select owner_account_id::text from agent_config where account_id = $1::uuid";

/// 그 에이전트 목록의 「키 넣기」 줄 전부와, 비밀 주인이 에이전트 주인(`$2`)인지 — 줄 잠금 순서를 고정하려고 id 순이다.
/// 주인이 다른 줄도 **목록에서는 뺀다**(K3): 지운 에이전트의 목록에 남으면 그 줄의 주인이 나중에 자기 목록에서 빼도
/// 「아직 쓰는 목록이 있음」으로 보여 비밀이 지워지지 않는다. 비밀까지 지우는 것은 주인이 같은 줄뿐이다.
pub const AGENT_ENTERED_SQL: &str = "select c.id::text, s.owner_account_id = $2::uuid from agent_exec_credential a \
       join exec_credential c on c.id = a.credential_id \
       join exec_key_link k on k.id = c.key_link_id \
       join secret s on s.id = k.secret_id \
      where a.agent_id = $1::uuid and c.kind = 'key' and s.exec_entered \
      order by c.id";

const AGENT_UNLIST_SQL: &str =
    "delete from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid";

/// 에이전트 지우기 tx 의 **맨 앞**에서 부른다 — 계정 행을 잠그기 전에 목록 잠금을 잡아야 넣기(목록 잠금 → 계정 FK)와
/// 순서가 엇갈리지 않는다. 꺼져 있으면 아무것도 안 한다.
pub async fn lock_agent(
    tx: &mut Transaction<'_, Postgres>,
    agent_id: &str,
) -> Result<(), sqlx::Error> {
    if !agent_drop_enabled() {
        return Ok(());
    }
    sqlx::query(AGENT_LOCK_SQL)
        .bind(agent_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// 지우는 에이전트의 「키 넣기」 줄을 그 목록에서 빼고, 어느 목록에도 안 남은 것은 줄·연결·비밀까지 지운다(같은 tx).
/// [`lock_agent`] 를 먼저 부른 tx 에서만 부른다. 지운 키 수를 돌려준다. 주인이 다른 「키 넣기」 줄은 목록에서만 빠지고
/// 그 비밀은 남는다. 옛 키 줄·풀·로컬 줄은 안 건드린다.
pub async fn drop_for_agent(
    tx: &mut Transaction<'_, Postgres>,
    agent_id: &str,
) -> Result<u64, sqlx::Error> {
    if !agent_drop_enabled() {
        return Ok(0);
    }
    let Some(owner) = sqlx::query_scalar::<_, Option<String>>(AGENT_OWNER_SQL)
        .bind(agent_id)
        .fetch_optional(&mut **tx)
        .await?
        .flatten()
    else {
        return Ok(0);
    };
    let ids: Vec<(String, bool)> = sqlx::query_as(AGENT_ENTERED_SQL)
        .bind(agent_id)
        .bind(&owner)
        .fetch_all(&mut **tx)
        .await?;
    let mut dropped = 0;
    for (id, own) in &ids {
        sqlx::query(CREDENTIAL_LOCK_SQL)
            .bind(id)
            .execute(&mut **tx)
            .await?;
        sqlx::query(AGENT_UNLIST_SQL)
            .bind(agent_id)
            .bind(id)
            .execute(&mut **tx)
            .await?;
        if *own && drop_if_orphan(tx, &owner, id).await? {
            dropped += 1;
        }
    }
    Ok(dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_entered_lines_owned_by_the_actor_and_unlisted_are_dropped() {
        assert!(ORPHAN_SQL.contains("s.exec_entered"));
        assert!(ORPHAN_SQL.contains("not k.kept"));
        assert!(ORPHAN_SQL.contains("s.owner_account_id = $1::uuid"));
        assert!(ORPHAN_SQL.contains("not exists (select 1 from agent_exec_credential"));
        assert!(SECRET_DELETE_SQL.contains("exec_entered"));
        assert!(SECRET_DELETE_SQL.contains("owner_account_id = $2::uuid"));
    }

    #[test]
    fn every_table_touched_is_in_the_privilege_list() {
        let has = |t: &str, p: &str| KEY_REMOVE_PRIVILEGES.contains(&(t, p));
        assert!(has("exec_credential", "DELETE"));
        assert!(has("exec_key_link", "DELETE"));
        assert!(has("secret", "DELETE"));
        assert!(has("secret.exec_entered", "SELECT"));
    }

    #[test]
    fn agent_drop_shares_the_list_lock_and_only_takes_the_owners_entered_lines() {
        assert_eq!(AGENT_LOCK_SQL, crate::core::exec_credential::ALLOW_LOCK_SQL);
        assert!(AGENT_ENTERED_SQL.contains("s.exec_entered"));
        // 주인 조건은 고르는 데가 아니라 「비밀까지 지울지」 칸이다 — 남의 줄도 죽은 목록에는 남기지 않는다.
        assert!(
            AGENT_ENTERED_SQL.starts_with("select c.id::text, s.owner_account_id = $2::uuid from")
        );
        assert!(!AGENT_ENTERED_SQL.contains("and s.owner_account_id"));
        assert!(AGENT_ENTERED_SQL.contains("c.kind = 'key'"));
        assert!(AGENT_ENTERED_SQL.ends_with("order by c.id"));
        assert!(AGENT_DROP_PRIVILEGES.contains(&("agent_exec_credential", "DELETE")));
    }
}
