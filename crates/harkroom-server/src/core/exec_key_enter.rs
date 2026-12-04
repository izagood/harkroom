//! 키 넣기 한 동작(K1) — `POST /exec/agents/{agentId}/keys`. 값 하나와 공급자 하나를 받아 **한 tx** 로
//! 비밀 → 봉인 1판 → 키 연결 → 키 줄 → 부여 → 허용 목록 끝(첫 줄이면 기본)까지 세운다. 하나라도 실패하면 아무것도 남지 않는다.
//!
//! - 누가: **그 에이전트의 주인인 사람**만. 에이전트 계정·오퍼레이터 토큰은 거절이고, 주인이 아닌 것과 에이전트가 없는 것을
//!   가르지 않는다(둘 다 `Forbidden`). 관리자여도 남의 에이전트에는 못 넣는다 — 비밀 주인 = 에이전트 주인이어야 값이 꺼내진다.
//! - 주소: 서버가 가진 공급자 표([`PROVIDERS`])에서만 고른다. 직접 주소(`baseUrl`)는 관리자이면서 주인인 사람만.
//! - 값: 답·감사·오류·로그 어디에도 싣지 않는다. 끝 글자도 저장하지 않는다(이름에도 넣지 않는다).
//! - 부여는 모든 채널·기기 안 고름(= 도는 기기 중 내 기기 전부, `secret_device::unbound_ok`).
//! - 기존 턴 길(자격 고르기·값 꺼내기 사슬)은 고치지 않는다 — 이 길이 세우는 줄은 옛 키 줄과 같은 모양이다.
use super::exec_combo::{ComboError, base_url_ok, can_manage};
use crate::auth::{Account, Auth};
use serde_json::Value;

/// 키 값 상한(바이트). API 키는 한 줄 글이다.
pub const KEY_MAX_BYTES: usize = 4 * 1024;
/// 한 에이전트가 가질 수 있는 「키 넣기」 줄 수.
pub const KEYS_PER_AGENT_MAX: i64 = 8;

/// 공급자 한 줄 — 주소는 **뿌리**다(러너가 하네스마다 `/v1` 을 붙인다). `harnesses` 는 그 주소의 프로토콜로 도는 하네스다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provider {
    pub id: &'static str,
    pub label: &'static str,
    pub base_url: &'static str,
    pub harnesses: &'static [&'static str],
}

/// 서버가 아는 공급자 — 러너 lane 이 쓰는 프로토콜에 맞춘다: claude-code·opencode·kilo 는 Anthropic 꼴,
/// codex(responses)·pi·omp(chat completions)는 OpenAI 꼴.
pub const PROVIDERS: &[Provider] = &[
    Provider {
        id: "anthropic",
        label: "Anthropic",
        base_url: "https://api.anthropic.com",
        harnesses: &["claude-code", "opencode", "kilo"],
    },
    Provider {
        id: "openai",
        label: "OpenAI",
        base_url: "https://api.openai.com",
        harnesses: &["codex", "pi", "omp"],
    },
];

pub fn provider(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.id == id)
}

/// 이 길이 더 쓰는 권한 — 새 칸. 나머지는 비밀 쓰기·부여·키 연결·자격 줄 길이 이미 가진 것을 쓴다(`main.rs` 가 함께 본다).
pub const EXEC_KEY_ENTER_PRIVILEGES: &[(&str, &str)] = &[
    ("secret.exec_entered", "INSERT"),
    ("secret.exec_entered", "SELECT"),
    ("secret_grant", "INSERT"),
    ("exec_key_link", "INSERT"),
];

/// 받은 입력 — 값은 여기 싣지 않는다(따로 `Zeroizing` 으로 든다).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInput {
    /// 공급자 id, 직접 주소면 `None`.
    pub provider: Option<&'static str>,
    pub label: String,
    pub base_url: String,
    pub harnesses: Vec<String>,
}

/// `{ provider | baseUrl, value, harness }` 를 푼다. `harness` 는 그 에이전트의 하네스다(서버가 읽어 준다) —
/// 공급자가 그 하네스의 프로토콜과 맞지 않으면 거절한다. 직접 주소는 `can_manage` 일 때만 받는다.
pub fn parse(
    body: &Value,
    account: &Account,
    auth: &Auth,
    harness: &str,
) -> Result<KeyInput, ComboError> {
    let o = body.as_object().ok_or(ComboError::Invalid("body"))?;
    if o.keys()
        .any(|k| !matches!(k.as_str(), "provider" | "baseUrl" | "value"))
    {
        return Err(ComboError::Invalid("body"));
    }
    if !super::exec_credential::KEY_HARNESSES.contains(&harness) {
        return Err(ComboError::Invalid("harness"));
    }
    match (o.get("provider"), o.get("baseUrl")) {
        (Some(Value::String(id)), None) => {
            let p = provider(id).ok_or(ComboError::Invalid("provider"))?;
            if !p.harnesses.contains(&harness) {
                return Err(ComboError::Invalid("provider"));
            }
            Ok(KeyInput {
                provider: Some(p.id),
                label: p.label.to_owned(),
                base_url: p.base_url.to_owned(),
                harnesses: vec![harness.to_owned()],
            })
        }
        (None, Some(Value::String(raw))) => {
            if !can_manage(account, auth) {
                return Err(ComboError::Forbidden);
            }
            let base_url = base_url_ok(raw).ok_or(ComboError::Invalid("baseUrl"))?;
            Ok(KeyInput {
                provider: None,
                label: "custom".to_owned(),
                base_url,
                harnesses: vec![harness.to_owned()],
            })
        }
        _ => Err(ComboError::Invalid("provider")),
    }
}

/// 키 값 — 앞뒤 공백을 뗀 한 줄. 비었거나 [`KEY_MAX_BYTES`] 를 넘거나 공백·제어 문자가 섞였으면 `None`.
/// 오류에는 값을 싣지 않는다.
pub fn key_value(body: &Value) -> Option<zeroize::Zeroizing<Vec<u8>>> {
    let s = body.get("value")?.as_str()?.trim();
    (!s.is_empty()
        && s.len() <= KEY_MAX_BYTES
        && !s.chars().any(|c| c.is_control() || c.is_whitespace()))
    .then(|| zeroize::Zeroizing::new(s.as_bytes().to_vec()))
}

/// 서버가 짓는 이름 셋 — 비밀 id(uuid)에서만 만든다. 값·끝 글자는 넣지 않는다.
/// 비밀 이름은 `^[a-z0-9][a-z0-9_-]{0,63}$`, 연결·줄 이름은 64자 안이고 표 전체에서 유일해야 한다.
pub fn names(secret_id: &str, label: &str) -> (String, String, String) {
    let hex: String = secret_id.chars().filter(|c| *c != '-').collect();
    let short: String = hex.chars().take(8).collect();
    (
        format!("exec-{hex}"),
        format!("exec:{hex}"),
        format!("API key · {label} · {short}"),
    )
}

/// 그 에이전트의 주인(`$1`)일 때만 하네스를 돌려준다 — 지워진 에이전트·남의 에이전트는 0줄.
pub const AGENT_HARNESS_SQL: &str = "select c.harness from agent_config c join account a on a.id = c.account_id \
      where c.account_id = $2::uuid and c.owner_account_id = $1::uuid \
        and a.kind = 'agent' and a.deleted_at is null";

/// 그 에이전트 목록에 든 「키 넣기」 줄 수 — 상한([`KEYS_PER_AGENT_MAX`]) 판정용. 허용 목록 잠금 뒤에 센다.
pub const ENTERED_COUNT_SQL: &str = "select count(*) from agent_exec_credential a \
       join exec_credential c on c.id = a.credential_id \
       join exec_key_link k on k.id = c.key_link_id \
       join secret s on s.id = k.secret_id \
      where a.agent_id = $1::uuid and s.exec_entered";

/// 비밀 줄 — 주인은 넣는 사람(`$3`), 표지를 세운다. 같은 tx 에서 주인을 다시 본다(`AGENT_HARNESS_SQL` 과 같은 조건).
pub const SECRET_INSERT_SQL: &str = "insert into secret (id, name, kind, filename, description, owner_account_id, exec_entered) \
     select $1::uuid, $2, 'text', null, '', $3::uuid, true \
       from agent_config c join account a on a.id = c.account_id \
      where c.account_id = $4::uuid and c.owner_account_id = $3::uuid \
        and a.kind = 'agent' and a.deleted_at is null \
     returning 1";

/// 부여 — 이 에이전트·모든 채널·기기 안 고름. 새 비밀이라 겹칠 줄이 없다.
pub const GRANT_INSERT_SQL: &str = "insert into secret_grant (secret_id, agent_id, channel_id, operator_id, granted_by) \
     values ($1::uuid, $2::uuid, null, null, $3::uuid)";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::Via;
    use serde_json::json;

    fn account(kind: &str, role: &str) -> Account {
        Account {
            id: "00000000-0000-4000-8000-000000000001".into(),
            handle: "h".into(),
            display_name: "H".into(),
            kind: kind.into(),
            is_admin: matches!(role, "owner" | "admin"),
            role: role.into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        }
    }
    fn via() -> Auth {
        Auth {
            via: Some(Via::Session),
            ..Auth::default()
        }
    }

    #[test]
    fn provider_must_match_the_harness_protocol() {
        let m = account("human", "member");
        let ok = parse(
            &json!({"provider": "anthropic", "value": "k"}),
            &m,
            &via(),
            "claude-code",
        )
        .unwrap();
        assert_eq!(ok.base_url, "https://api.anthropic.com");
        assert_eq!(ok.harnesses, vec!["claude-code"]);
        assert!(matches!(
            parse(
                &json!({"provider": "openai", "value": "k"}),
                &m,
                &via(),
                "claude-code"
            ),
            Err(ComboError::Invalid("provider"))
        ));
        assert!(
            parse(
                &json!({"provider": "openai", "value": "k"}),
                &m,
                &via(),
                "codex"
            )
            .is_ok()
        );
        assert!(matches!(
            parse(
                &json!({"provider": "nope", "value": "k"}),
                &m,
                &via(),
                "codex"
            ),
            Err(ComboError::Invalid("provider"))
        ));
    }

    #[test]
    fn every_key_harness_has_exactly_one_provider() {
        for h in super::super::exec_credential::KEY_HARNESSES {
            let n = PROVIDERS.iter().filter(|p| p.harnesses.contains(h)).count();
            assert_eq!(n, 1, "{h}");
        }
        for p in PROVIDERS {
            assert_eq!(base_url_ok(p.base_url).as_deref(), Some(p.base_url));
        }
    }

    #[test]
    fn custom_address_is_for_managers_only() {
        let body = json!({"baseUrl": "https://gw.example.com", "value": "k"});
        assert!(matches!(
            parse(&body, &account("human", "member"), &via(), "codex"),
            Err(ComboError::Forbidden)
        ));
        let ok = parse(&body, &account("human", "admin"), &via(), "codex").unwrap();
        assert_eq!(ok.provider, None);
        assert!(matches!(
            parse(
                &json!({"baseUrl": "http://gw.example.com", "value": "k"}),
                &account("human", "admin"),
                &via(),
                "codex"
            ),
            Err(ComboError::Invalid("baseUrl"))
        ));
        // 둘 다 주거나 둘 다 없으면 거절. 모르는 칸도 거절.
        for b in [
            json!({"value": "k"}),
            json!({"provider": "openai", "baseUrl": "https://gw.example.com", "value": "k"}),
            json!({"provider": "openai", "value": "k", "name": "x"}),
        ] {
            assert!(parse(&b, &account("human", "admin"), &via(), "codex").is_err());
        }
    }

    #[test]
    fn key_value_is_one_trimmed_line_within_the_cap() {
        assert_eq!(
            key_value(&json!({"value": "  sk-abc \n"}))
                .unwrap()
                .as_slice(),
            b"sk-abc"
        );
        for bad in [
            json!({}),
            json!({"value": ""}),
            json!({"value": "a b"}),
            json!({"value": 3}),
        ] {
            assert!(key_value(&bad).is_none());
        }
        assert!(key_value(&json!({"value": "a".repeat(KEY_MAX_BYTES)})).is_some());
        assert!(key_value(&json!({"value": "a".repeat(KEY_MAX_BYTES + 1)})).is_none());
    }

    #[test]
    fn names_come_from_the_secret_id_only() {
        let (secret, link, line) = names("0a1b2c3d-0000-4000-8000-000000000001", "Anthropic");
        assert_eq!(secret, "exec-0a1b2c3d000040008000000000000001");
        assert_eq!(link, "exec:0a1b2c3d000040008000000000000001");
        assert_eq!(line, "API key · Anthropic · 0a1b2c3d");
        assert!(secret.len() <= 64 && link.len() <= 64 && line.chars().count() <= 64);
    }

    #[test]
    fn writes_recheck_the_owner_in_the_same_statement() {
        for sql in [AGENT_HARNESS_SQL, SECRET_INSERT_SQL] {
            assert!(sql.contains("c.owner_account_id = $"));
            assert!(sql.contains("a.deleted_at is null"));
        }
        assert!(SECRET_INSERT_SQL.contains("exec_entered"));
        assert!(GRANT_INSERT_SQL.contains("null, null"));
    }
}
