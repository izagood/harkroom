//! 반납 알림(X4b, 자격 설계 최종판 harkroom://message/2974cf31-a1ec-4d62-8600-86c05c3a9fe2 의 X4b 줄).
//!
//! 턴 임대가 끝나면(`POST /agent/turn-leases/{id}/end` 성공) 그 임대가 쓴 자격 줄 하나가 풀린다. 단계 고르기가 `on` 이면
//! 「T* 안이 모두 바쁨 → 기다림」으로 판에 남은 일이 있을 수 있으니, 그 자격을 **가진**(있음) 기기 가운데 그 에이전트를 잡을
//! **자격이 있는**(허용) 기기에 `work.nudge`(에이전트 id 만)를 보낸다. 받은 기기는 pull 주기(15초)를 기다리지 않고 곧 묻는다.
//!
//! - **알림일 뿐이다**: 잡을지는 받은 기기의 `work.pull` 이 잡기 술어·단계 문지기(`T_o = T*`)로 처음부터 다시 본다. 놓쳐도 pull 주기가 줍는다.
//! - 스위치: `HARKROOM_CRED_TIER=on` 일 때만 보낸다. 꺼짐·그림자는 아무것도 하지 않는다(지금 그대로).
//!   받을 기기는 여러 기기 잡기(X4a-2, `CRED_TIER=on ∧ MULTI_DEVICE=on`)가 꺼져 있으면 배정 기기만이다 — 잡기와 같은 술어.
//! - 프레임은 에이전트 id 뿐이다 — 자격 이름·줄 id·스레드를 싣지 않는다(security X4b).
//! - hello 에 `workNudge: true` 를 밝힌 연결에만 보낸다. 옛 오퍼레이터는 받지 않는다(pull 주기 그대로).
//! - 요청 밖에서 돈다. 줄이 차면(밀리면) 버린다 — 응답·임대 끝은 그대로다. 읽기가 실패하면 보내지 않고 한 줄 남긴다.
use super::operator_hub::OperatorHub;
use sqlx::PgPool;
use std::sync::OnceLock;
use tokio::sync::mpsc;

/// 기다리는 알림 상한 — 넘치면 버린다(알림이라 잃어도 pull 이 줍는다).
pub const QUEUE: usize = 256;

/// 이 일꾼이 읽는 칸(쓰기 역할). 하나라도 없으면 띄우지 않는다.
pub const RELEASE_NUDGE_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease.credential_id", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("credential_presence", "SELECT"),
    ("exec_credential.owner_account_id", "SELECT"),
    ("operator.last_seen_at", "SELECT"),
    ("agent_operator_allow", "SELECT"),
    ("agent_assignment", "SELECT"),
    ("work", "SELECT"),
];

static TX: OnceLock<mpsc::Sender<String>> = OnceLock::new();

/// 지금 보내나(순수) — 단계 고르기가 `on` 일 때만.
pub fn wanted(mode: Option<super::cred_tier::Mode>) -> bool {
    mode == Some(super::cred_tier::Mode::On)
}

/// 임대 끝내기가 **성공한 뒤** 부른다. 꺼져 있거나 일꾼이 없거나 줄이 차면 아무것도 하지 않는다.
pub fn lease_ended(lease_id: &str) {
    if !wanted(super::cred_tier::mode()) {
        return;
    }
    if let Some(tx) = TX.get() {
        let _ = tx.try_send(lease_id.to_owned());
    }
}

/// 그 임대의 받을 기기·에이전트 — (기기, 에이전트). `operators` 는 알림을 받겠다고 밝히고 붙어 있는 기기.
pub async fn targets(
    pool: &PgPool,
    lease_id: &str,
    operators: &[String],
    multi: bool,
) -> sqlx::Result<Vec<(String, String)>> {
    if operators.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(super::work_claim::nudge_targets_sql(multi))
        .bind(lease_id)
        .bind(operators)
        .fetch_all(pool)
        .await
}

/// 일꾼을 띄운다 — 권한을 본 뒤, 끝난 임대마다 받을 기기를 읽어 알린다. 단계 스위치는 [`lease_ended`] 가 볼 때마다 본다
/// (스위치는 기동 중 권한을 본 뒤 켜지므로, 띄울 때가 아니라 넣을 때 본다).
pub fn spawn(write: PgPool, hub: OperatorHub) {
    let (tx, mut rx) = mpsc::channel::<String>(QUEUE);
    if TX.set(tx).is_err() {
        return;
    }
    tokio::spawn(async move {
        match crate::write::missing_in(&write, RELEASE_NUDGE_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => {}
            Ok(m) => {
                eprintln!("core: release nudge off (missing {})", m.join(", "));
                return;
            }
            Err(_) => {
                eprintln!("core: release nudge off (privilege check failed)");
                return;
            }
        }
        eprintln!("core: release nudge ready (sends only while HARKROOM_CRED_TIER=on)");
        while let Some(lease) = rx.recv().await {
            let operators = hub.nudge_capable_ids();
            let multi = super::work_claim::multi_device_now();
            match targets(&write, &lease, &operators, multi).await {
                Ok(rows) => {
                    for (operator, agent) in rows {
                        hub.send_nudge(&operator, &agent);
                    }
                }
                Err(e) => eprintln!("core: release nudge read failed lease={lease}: {e}"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::cred_tier::Mode;

    #[test]
    fn nudges_only_when_the_tier_switch_is_on() {
        assert!(wanted(Some(Mode::On)));
        assert!(!wanted(Some(Mode::Shadow)), "그림자는 그대로");
        assert!(!wanted(None), "꺼짐은 그대로");
    }
}
