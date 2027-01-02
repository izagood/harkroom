//! API 키 줄을 쓸 기기 — `agent_exec_credential_device`(migration 298)와 `agent_exec_credential.devices_open`(327).
//!
//! 키 줄은 여기 적힌 기기에서만 쓴다. 판정은 SQL 함수 `exec_key_devices` 하나이고 고르기([`super::cred_tier`])·키를 주기 직전의
//! 판정([`super::agent_exec_credential::judge`])·비밀을 쓰는 길([`secret_denied`])·화면([`super::exec_line_status`])이
//! 모두 그것을 읽는다. 좁히기만 한다 — 부여와 기기 판정은 따로 지나야 한다. 앱이 보낸 기기는 「주인이 고른 기기」이지 그 컴퓨터에서 넣었다는 증거가 아니다.
//!
//! - 받는 기기는 넣는 사람의 폐기되지 않은 기기뿐이다. 남의 기기·없는 기기·폐기된 기기는 가르지 않고 요청을 거절한다 —
//!   적지 않고 넘어가면 사람은 그 기기로 정해진 줄 안다.
//! - 스위치 `HARKROOM_KEY_DEVICES`(기본 `off`)가 `on` 일 때만 막는다. `shadow` 는 막았을 것을 적기만 한다.
//! - 이미 있는 줄에 다시 주면 **산 기기가 하나도 안 적힌 줄만** 채운다. 아직 안 고른 옛 줄은 그대로 두고, 적힌 기기를 바꾸거나 옛
//!   줄을 좁히는 길은 [`set`] 하나다.
//! - 답의 `deviceRecorded` 는 보낸 기기가 그 줄에 적혀 있는지다. 못 적었으면 거짓이라 앱이 적힌 줄 알고 넘어가지 않는다.
//! - `operatorId` 가 없으면(옛 앱·브라우저) 적지 않는다. 그 줄은 기기를 고를 때까지 어디서도 쓰이지 않는다. 327 앞부터 있던 안 고른
//!   줄만 고를 때까지 전처럼 돈다(`devices_open`).
//! - 기기를 다시 등록하면(`replaces`) 새 기기를 적는다([`replace_in`]).
//! - 표나 권한이 없으면 [`enable`] 이 서지 않고, 적기만 꺼진 채 키 넣기가 그대로 돈다.
use super::exec_combo::ComboError;
use std::sync::atomic::{AtomicBool, Ordering};

/// 이 파일이 쓰는 것. 나머지 표는 키 넣기 길이 이미 읽는다.
pub const LINE_DEVICE_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_exec_credential_device", "SELECT"),
    ("agent_exec_credential_device", "INSERT"),
    ("agent_exec_credential", "SELECT"),
    ("agent_exec_credential", "UPDATE"),
    ("exec_credential", "SELECT"),
    ("operator.id", "SELECT"),
    ("operator.owner_account_id", "SELECT"),
    ("operator.revoked_at", "SELECT"),
];

/// 기기 목록 바꾸기([`set`])가 더 쓰는 것. 없으면 그 길만 안 붙는다.
pub const DEVICE_SET_PRIVILEGES: &[(&str, &str)] = &[("agent_exec_credential_device", "DELETE")];

/// 측정 종류 — `shadow` 에서 막았을 것 한 건. `account_id` 는 에이전트, `ref_id` 는 기기, `detail.path` 는 `turn`·`name`·`api`.
pub const KIND_WOULD_DENY: &str = "exec.key_device_shadow";
/// 비밀을 쓰는 길을 막았을 때 접근 기록(`secret_access_log.reason`)의 사유.
pub const DENY_REASON: &str = "key_device";

fn mode() -> &'static str {
    super::switches::read(&super::switches::KEY_DEVICES)
}

/// 고르지 않은 기기를 막는가(스위치 `HARKROOM_KEY_DEVICES=on`). 도는 기기를 줄에서 정하면 스위치와 상관없이 막는다.
pub fn enforced() -> bool {
    mode() == "on" || super::run_device::on()
}

/// 이 줄을 이 기기에서 못 쓰나(순수). `ids` 는 `exec_key_devices` 의 답, `lines` 는 도는 기기를 줄에서 정하는가 —
/// 그때는 아직 안 고른 옛 줄(`None`)도 쓸 기기가 없는 것이다.
pub(crate) fn off_here(ids: Option<&[String]>, device: &str, lines: bool) -> bool {
    ids.map_or(lines, |ids| !ids.iter().any(|d| d == device))
}

/// `shadow` 면 막았을 것을 적는다. 비밀 이름·값은 싣지 않는다.
pub(crate) fn note_would_deny(agent: &str, device: &str, credential: Option<&str>, path: &str) {
    if mode() != "shadow" {
        return;
    }
    super::measure::record(super::measure::Event {
        kind: KIND_WOULD_DENY,
        account_id: Some(agent.to_owned()),
        channel_id: None,
        thread_root_id: None,
        ref_id: Some(device.to_owned()),
        value: None,
        detail: Some(serde_json::json!({ "credentialId": credential, "path": path })),
    });
}

/// 비밀을 쓰는 길의 기기 판정 — 참이면 부른 쪽이 거절한다. `shadow` 는 막았을 것을 적고 거짓이다. 막는 값인데 못 읽으면 `Err` 라
/// 통과로 읽히지 않는다. 스위치가 꺼져 있으면 묻지 않는다. `path` 는 측정에 적는 길 이름이다.
pub(crate) async fn secret_denied(
    pool: &sqlx::PgPool,
    agent: &str,
    secret: &str,
    device: &str,
    path: &str,
) -> sqlx::Result<bool> {
    let enforced = enforced();
    if !enforced && mode() == "off" {
        return Ok(false);
    }
    let blocked: sqlx::Result<bool> = sqlx::query_scalar(SECRET_BLOCKED_SQL)
        .bind(agent)
        .bind(secret)
        .bind(device)
        .bind(super::run_device::on())
        .fetch_one(pool)
        .await;
    match blocked {
        Ok(true) if !enforced => {
            note_would_deny(agent, device, None, path);
            Ok(false)
        }
        Err(_) if !enforced => {
            eprintln!("core: exec key device shadow read failed");
            Ok(false)
        }
        r => r,
    }
}

/// 한 줄에 고를 수 있는 기기 수.
pub const DEVICES_MAX: usize = 32;

static ON: AtomicBool = AtomicBool::new(false);
static SET: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`LINE_DEVICE_PRIVILEGES`]·[`DEVICE_SET_PRIVILEGES`] 를 확인한 뒤 한 번 부른다.
pub fn enable_set() {
    SET.store(true, Ordering::Relaxed);
}

pub fn set_on() -> bool {
    SET.load(Ordering::Relaxed)
}

/// 기동 때 권한을 확인한 뒤 한 번 부른다.
pub fn enable() {
    ON.store(true, Ordering::Relaxed);
}

/// 목록에 있는 키 줄 하나에 기기 하나. `$1` 넣는 사람 · `$2` 에이전트 · `$3` 줄 · `$4` 기기.
/// 에이전트 주인과 기기 주인이 모두 넣는 사람일 때만 한 줄이 선다.
pub const DEVICE_INSERT_SQL: &str = "insert into agent_exec_credential_device (agent_id, credential_id, operator_id, added_by) \
     select a.agent_id, a.credential_id, o.id, $1::uuid \
       from agent_exec_credential a \
       join exec_credential c on c.id = a.credential_id and c.kind = 'key' \
       join agent_config g on g.account_id = a.agent_id and g.owner_account_id = $1::uuid \
       join operator o on o.id = $4::uuid and o.owner_account_id = $1::uuid and o.revoked_at is null \
      where a.agent_id = $2::uuid and a.credential_id = $3::uuid";

/// [`DEVICE_INSERT_SQL`] 과 같은 조건으로, 이미 고른 줄에만 기기를 더한다. 바인드도 같다.
pub const DEVICE_ADD_SQL: &str = "insert into agent_exec_credential_device (agent_id, credential_id, operator_id, added_by) \
     select a.agent_id, a.credential_id, o.id, $1::uuid \
       from agent_exec_credential a \
       join exec_credential c on c.id = a.credential_id and c.kind = 'key' \
       join agent_config g on g.account_id = a.agent_id and g.owner_account_id = $1::uuid \
       join operator o on o.id = $4::uuid and o.owner_account_id = $1::uuid and o.revoked_at is null \
      where a.agent_id = $2::uuid and a.credential_id = $3::uuid and not a.devices_open \
     on conflict do nothing";

/// 이미 있는 줄이 산 기기를 하나도 안 적었나. 아직 안 고른 옛 줄은 아니다 — 키를 다시 준 것만으로 좁히지 않는다. `$1` 에이전트 · `$2` 줄.
pub const DEVICE_UNKNOWN_SQL: &str = "select not exists (select 1 from agent_exec_credential x \
        where x.agent_id = $1::uuid and x.credential_id = $2::uuid and x.devices_open) and not exists ( \
       select 1 from agent_exec_credential_device d join operator o on o.id = d.operator_id \
        where d.agent_id = $1::uuid and d.credential_id = $2::uuid and o.revoked_at is null)";

/// 그 줄에 이 기기가 적혀 있나. `$3` 기기.
pub const DEVICE_ON_LINE_SQL: &str = "select exists ( \
       select 1 from agent_exec_credential_device \
        where agent_id = $1::uuid and credential_id = $2::uuid and operator_id = $3::uuid)";

/// `$1` 사람의 폐기되지 않은 기기인가. `$2` 기기.
pub const DEVICE_MINE_SQL: &str = "select exists ( \
       select 1 from operator where id = $2::uuid and owner_account_id = $1::uuid and revoked_at is null)";

/// 골랐다 — 이 뒤로는 적힌 기기만 본다. 되돌리는 문장은 두지 않는다. `$1` 에이전트 · `$2` 줄.
pub const CHOSEN_SQL: &str = "update agent_exec_credential set devices_open = false \
      where agent_id = $1::uuid and credential_id = $2::uuid and devices_open";

/// 그 비밀을 이 기기에서 못 쓰나. `$1` 에이전트 · `$2` 비밀 · `$3` 기기 · `$4` 도는 기기를 줄에서 정하는가(그때는 아직 안 고른 옛 줄도
/// 막는다). 이 에이전트의 키 줄이 있으면 그 줄만 본다. 없으면 그 키를 쓰는 줄 가운데 하나라도 이 기기를 골랐어야 한다 — 지금 있는
/// 에이전트의 줄을 먼저 보고, 그것도 없을 때만 나머지 줄을 본다. 줄이 아예 없는
/// 「키 넣기」 비밀은 쓸 기기가 없고, 그 밖의 비밀은 걸리지 않는다.
pub const SECRET_BLOCKED_SQL: &str = "with line as ( \
       select x.agent_id = $1::uuid as mine, \
              exists (select 1 from account a where a.id = x.agent_id and a.deleted_at is null) as live, \
              coalesce($3::uuid = any (exec_key_devices(x.agent_id, x.credential_id)), not $4::bool) as here \
         from agent_exec_credential x \
         join exec_credential c on c.id = x.credential_id and c.kind = 'key' \
         join exec_key_link k on k.id = c.key_link_id \
        where k.secret_id = $2::uuid) \
     select coalesce((select not bool_or(here) from line where mine), \
                     (select not bool_or(here) from line where live), \
                     (select not bool_or(here) from line), \
                     (select exec_entered from secret where id = $2::uuid), false)";

/// 다시 등록한 기기 — 옛 기기가 적힌 줄에 새 기기를 적는다. 옛 줄은 폐기된 기기라 읽히지 않는다. `$1` 옛 기기 · `$2` 새 기기.
pub const DEVICE_REPLACE_SQL: &str = "insert into agent_exec_credential_device (agent_id, credential_id, operator_id, added_by) \
     select agent_id, credential_id, $2::uuid, added_by from agent_exec_credential_device where operator_id = $1::uuid \
     on conflict do nothing";

/// 내 에이전트의 내 키 줄인가. `$1` 사람 · `$2` 에이전트 · `$3` 줄.
pub const MY_LINE_SQL: &str = "select exists ( \
       select 1 from agent_exec_credential a \
         join exec_credential c on c.id = a.credential_id and c.kind = 'key' \
         join agent_config g on g.account_id = a.agent_id and g.owner_account_id = $1::uuid \
        where a.agent_id = $2::uuid and a.credential_id = $3::uuid)";

/// 그 줄에 적힌 기기(폐기된 것도). `$1` 에이전트 · `$2` 줄.
pub const DEVICES_ON_LINE_SQL: &str = "select operator_id::text from agent_exec_credential_device \
      where agent_id = $1::uuid and credential_id = $2::uuid order by operator_id";

/// 고른 목록에 없는 기기를 뺀다. `$3` 고른 기기들.
pub const DEVICES_DROP_SQL: &str = "delete from agent_exec_credential_device \
      where agent_id = $1::uuid and credential_id = $2::uuid and operator_id <> all ($3::text[]::uuid[])";

/// 보낸 기기가 어떻게 됐나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded {
    /// 적히지 않았다 — 기기를 안 보냈거나, 기록이 꺼졌거나, 줄에 다른 기기가 적혀 있다.
    No,
    /// 전부터 적혀 있었다.
    Before,
    /// 이 요청이 적었다.
    Now,
}

impl Recorded {
    /// 답의 `deviceRecorded`.
    pub fn on_line(self) -> bool {
        self != Self::No
    }
}

/// 보낸 기기가 내 산 기기인지만 본다 — 줄을 넣지 않는 요청도 남의 기기를 조용히 받지 않게 한다.
pub(crate) async fn check_in(
    tx: &mut sqlx::PgConnection,
    actor: &str,
    device: Option<&str>,
) -> Result<(), ComboError> {
    let Some(device) = device.filter(|_| ON.load(Ordering::Relaxed)) else {
        return Ok(());
    };
    let mine: bool = sqlx::query_scalar(DEVICE_MINE_SQL)
        .bind(actor)
        .bind(device)
        .fetch_one(tx)
        .await?;
    if mine {
        Ok(())
    } else {
        Err(ComboError::Invalid("operatorId"))
    }
}

/// **이미 있던** 줄 — 기기 모름이면 채우고, 아니면 그대로 둔다. 그 에이전트의 목록 잠금을 잡은 tx 에서 부른다.
pub(crate) async fn fill_in(
    tx: &mut sqlx::PgConnection,
    actor: &str,
    agent_id: &str,
    credential_id: &str,
    device: Option<&str>,
) -> Result<Recorded, ComboError> {
    check_in(&mut *tx, actor, device).await?;
    let Some(sent) = device.filter(|_| ON.load(Ordering::Relaxed)) else {
        return Ok(Recorded::No);
    };
    let unknown: bool = sqlx::query_scalar(DEVICE_UNKNOWN_SQL)
        .bind(agent_id)
        .bind(credential_id)
        .fetch_one(&mut *tx)
        .await?;
    if unknown {
        return record_in(tx, actor, agent_id, credential_id, device).await;
    }
    let there: bool = sqlx::query_scalar(DEVICE_ON_LINE_SQL)
        .bind(agent_id)
        .bind(credential_id)
        .bind(sent)
        .fetch_one(tx)
        .await?;
    Ok(if there {
        Recorded::Before
    } else {
        Recorded::No
    })
}

/// 줄을 **새로** 넣은 tx 안에서 부른다. `Err` 면 부른 쪽이 tx 를 버린다.
pub(crate) async fn record_in(
    tx: &mut sqlx::PgConnection,
    actor: &str,
    agent_id: &str,
    credential_id: &str,
    device: Option<&str>,
) -> Result<Recorded, ComboError> {
    let Some(device) = device.filter(|_| ON.load(Ordering::Relaxed)) else {
        return Ok(Recorded::No);
    };
    let done = sqlx::query(DEVICE_INSERT_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(credential_id)
        .bind(device)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
        return Err(ComboError::Invalid("operatorId"));
    }
    Ok(Recorded::Now)
}

async fn chosen_in(
    tx: &mut sqlx::PgConnection,
    agent_id: &str,
    credential_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(CHOSEN_SQL)
        .bind(agent_id)
        .bind(credential_id)
        .execute(tx)
        .await
        .map(|_| ())
}

/// 기기를 더하며 함께 넣은 줄 — 키 줄이면 그 기기를 쓸 기기에 더하고, 새로 더했으면 `true`. 키가 아니거나 아직 안 고른 옛 줄이면
/// 아무것도 안 한다(옛 줄을 여기서 좁히면 이미 돌던 기기가 멈춘다). [`set`] 처럼 사람의 로그인 세션만 부른다 — 부른 쪽이 본다.
pub(crate) async fn add_in(
    tx: &mut sqlx::PgConnection,
    actor: &str,
    agent_id: &str,
    credential_id: &str,
    device: &str,
) -> Result<bool, sqlx::Error> {
    if !ON.load(Ordering::Relaxed) {
        return Ok(false);
    }
    sqlx::query(DEVICE_ADD_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(credential_id)
        .bind(device)
        .execute(tx)
        .await
        .map(|done| done.rows_affected() > 0)
}

/// 기기를 다시 등록하는 tx 안에서 부른다.
pub(crate) async fn replace_in(
    tx: &mut sqlx::PgConnection,
    old: &str,
    new: &str,
) -> Result<(), sqlx::Error> {
    if !ON.load(Ordering::Relaxed) {
        return Ok(());
    }
    sqlx::query(DEVICE_REPLACE_SQL)
        .bind(old)
        .bind(new)
        .execute(tx)
        .await
        .map(|_| ())
}

/// 바뀐 것 — 감사와 답에 싣는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    pub devices: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

/// 키 줄을 쓸 기기를 `devices` 로 바꾼다. 비면 어느 기기에서도 쓰지 않는다. 하나라도 내 산 기기가 아니면
/// 아무것도 바꾸지 않는다.
pub async fn set(
    pool: &sqlx::PgPool,
    actor: &str,
    agent_id: &str,
    credential_id: &str,
    devices: &[String],
) -> Result<Changed, ComboError> {
    let mut tx = pool.begin().await?;
    sqlx::query(super::exec_credential::ALLOW_LOCK_SQL)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    let mine: bool = sqlx::query_scalar(MY_LINE_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(credential_id)
        .fetch_one(&mut *tx)
        .await?;
    if !mine {
        return Err(ComboError::Forbidden);
    }
    let before: Vec<String> = sqlx::query_scalar(DEVICES_ON_LINE_SQL)
        .bind(agent_id)
        .bind(credential_id)
        .fetch_all(&mut *tx)
        .await?;
    sqlx::query(DEVICES_DROP_SQL)
        .bind(agent_id)
        .bind(credential_id)
        .bind(devices)
        .execute(&mut *tx)
        .await?;
    for d in devices {
        check_in(&mut tx, actor, Some(d)).await?;
        if !before.contains(d) {
            record_in(&mut tx, actor, agent_id, credential_id, Some(d)).await?;
        }
    }
    chosen_in(&mut tx, agent_id, credential_id).await?;
    tx.commit().await?;
    let not_in = |a: &[String], b: &[String]| -> Vec<String> {
        a.iter().filter(|x| !b.contains(x)).cloned().collect()
    };
    Ok(Changed {
        added: not_in(devices, &before),
        removed: not_in(&before, devices),
        devices: devices.to_vec(),
    })
}

/// `{ operatorIds: [uuid] }` — [`DEVICES_MAX`]개까지. 비면 이 키를 쓰는 기기가 없다(줄은 남는다). 같은 것은 하나로 센다.
pub fn devices_of(body: &serde_json::Value) -> Result<Vec<String>, ComboError> {
    let bad = || ComboError::Invalid("operatorIds");
    let list = body
        .get("operatorIds")
        .and_then(|v| v.as_array())
        .ok_or_else(bad)?;
    if list.len() > DEVICES_MAX {
        return Err(bad());
    }
    let mut out = Vec::with_capacity(list.len());
    for v in list {
        let id = v.as_str().ok_or_else(bad)?.to_ascii_lowercase();
        super::exec_combo::uuid(&id, "operatorIds")?;
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
}

/// 요청 본문의 `operatorId` — 없거나 null 이면 `None`, uuid 가 아니면 거절.
pub fn device_of(v: Option<&serde_json::Value>) -> Result<Option<String>, ComboError> {
    use serde_json::Value;
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            super::exec_combo::uuid(s, "operatorId")?;
            Ok(Some(s.clone()))
        }
        Some(_) => Err(ComboError::Invalid("operatorId")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_unchosen_line_is_off_only_when_devices_come_from_the_lines() {
        let a = ["a".to_owned()];
        for lines in [false, true] {
            assert!(!off_here(Some(&a), "a", lines));
            assert!(off_here(Some(&a), "b", lines));
            assert!(off_here(Some(&[]), "a", lines));
        }
        assert!(!off_here(None, "a", false));
        assert!(off_here(None, "a", true));
    }

    #[test]
    fn a_device_list_has_no_repeats_and_may_be_empty() {
        let id = "00000000-0000-4000-8000-00000000000a";
        let upper = id.to_uppercase();
        assert_eq!(
            devices_of(&json!({"operatorIds": [id, upper]})).unwrap(),
            [id]
        );
        assert!(devices_of(&json!({"operatorIds": []})).unwrap().is_empty());
        let many = vec![id; DEVICES_MAX + 1];
        for bad in [
            json!({}),
            json!({"operatorIds": id}),
            json!({"operatorIds": ["my-mac"]}),
            json!({"operatorIds": [1]}),
            json!({"operatorIds": many}),
        ] {
            assert!(matches!(
                devices_of(&bad),
                Err(ComboError::Invalid("operatorIds"))
            ));
        }
    }

    #[test]
    fn device_is_optional_and_must_be_an_id() {
        assert_eq!(device_of(None).unwrap(), None);
        assert_eq!(device_of(Some(&json!(null))).unwrap(), None);
        let id = "00000000-0000-4000-8000-000000000001";
        assert_eq!(device_of(Some(&json!(id))).unwrap().as_deref(), Some(id));
        for bad in [json!(""), json!("my-mac"), json!(1), json!([id])] {
            assert!(matches!(
                device_of(Some(&bad)),
                Err(ComboError::Invalid("operatorId"))
            ));
        }
    }
}
