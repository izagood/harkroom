//! API 키 줄을 쓸 기기 — `agent_exec_credential_device`(migration 298).
//!
//! 키를 넣거나 주는 요청이 `operatorId`(그 요청을 보낸 컴퓨터)를 실으면 줄을 넣는 tx 안에서 함께 적는다. **적기만 한다**:
//! 자격 고르기·비밀 꺼내기는 이 표를 읽지 않으므로 키가 쓰이는 기기는 그대로다.
//!
//! - 받는 기기는 넣는 사람의 폐기되지 않은 기기뿐이다. 남의 기기·없는 기기·폐기된 기기는 가르지 않고 요청을 거절한다 —
//!   적지 않고 넘어가면 사람은 그 기기로 정해진 줄 안다.
//! - `operatorId` 가 없으면(옛 앱·브라우저) 적지 않는다. 줄이 없는 것은 「기기 모름」이다.
//! - 표나 권한이 없으면 [`enable`] 이 서지 않고, 이 기록 없이 키 넣기가 그대로 돈다.
use super::exec_combo::ComboError;
use std::sync::atomic::{AtomicBool, Ordering};

/// 이 파일이 쓰는 것. 나머지 표는 키 넣기 길이 이미 읽는다.
pub const LINE_DEVICE_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_exec_credential_device", "SELECT"),
    ("agent_exec_credential_device", "INSERT"),
    ("agent_exec_credential", "SELECT"),
    ("exec_credential", "SELECT"),
    ("operator.id", "SELECT"),
    ("operator.owner_account_id", "SELECT"),
    ("operator.revoked_at", "SELECT"),
];

static ON: AtomicBool = AtomicBool::new(false);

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

/// 줄을 **새로** 넣은 tx 안에서 부른다. `Err` 면 부른 쪽이 tx 를 버린다.
pub(crate) async fn record_in(
    tx: &mut sqlx::PgConnection,
    actor: &str,
    agent_id: &str,
    credential_id: &str,
    device: Option<&str>,
) -> Result<(), ComboError> {
    let Some(device) = device.filter(|_| ON.load(Ordering::Relaxed)) else {
        return Ok(());
    };
    let done = sqlx::query(DEVICE_INSERT_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(credential_id)
        .bind(device)
        .execute(tx)
        .await?;
    if done.rows_affected() == 0 {
        return Err(ComboError::Invalid("operatorId"));
    }
    Ok(())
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
