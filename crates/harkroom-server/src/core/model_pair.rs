//! 모델과 연결의 짝 — 고른 연결에서 **쓸 수 없다고 확실히 아는** 모델인가.
//!
//! 단계 고르기([`super::cred_tier`], `on`)가 줄마다 이 판정을 붙인다. 안 맞는 줄은 「못 쓰는 줄」이라 다음 줄·다음 단계로 넘어가고,
//! 남은 줄이 없으면 턴을 띄우지 않는다([`super::agent_exec_credential::Denial::ModelMismatch`]). 판정에 쓰는 모델은 임대가 실을
//! 모델([`super::lease_model`])과 같은 차례로 읽는다.
//!
//! **모르면 막지 않는다.** 아는 것은 둘 다 분명할 때뿐이다:
//! - 연결: 구독 풀(claude-code·codex)과 공식 API 주소의 키. 직접 정한 주소의 키, 추가 설정이 붙은 키, 기기 로그인
//!   (그 기기의 설정이 다른 주소를 가리킬 수 있다), 여러 회사 모델을 받는 AI 도구는 모르는 연결이다.
//! - 모델: 이름의 머리로 회사를 아는 것([`family`]). 처음 보는 이름은 모르는 모델이다.
use super::agent_exec_credential::Row;

/// 모델을 만든 곳.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Anthropic,
    OpenAi,
    /// 위 둘이 아닌 것이 분명한 회사.
    Other,
}

/// 모델 이름을 어디서 가져왔나 — 고칠 곳을 가리킨다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum From {
    /// 연결 줄에 적힌 모델.
    Line,
    Thread,
    Agent,
    /// 고른 모델이 없다 — 골라야 쓸 수 있는 연결이다([`Row::lacks_model`]).
    Missing,
}

/// 안 맞는 짝의 모델.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Misfit {
    pub model: String,
    pub from: From,
    /// 에이전트 주인이 아닌 사람이 고른 스레드 모델이다 — 이 안 맞음으로는 다음 단계로 넘어가지 않는다([`super::cred_tier`]).
    pub holds_tier: bool,
}

/// Claude Code 가 받는 별칭.
const CLAUDE_ALIASES: &[&str] = &["fable", "opus", "sonnet", "haiku", "opusplan"];
const OPENAI_HEADS: &[&str] = &["gpt-", "chatgpt-", "codex-", "o1-", "o3-", "o4-"];
const OPENAI_NAMES: &[&str] = &["o1", "o3"];
const OTHER_HEADS: &[&str] = &[
    "glm-",
    "gemini-",
    "gemma-",
    "kimi-",
    "deepseek-",
    "qwen",
    "minimax-",
    "grok-",
    "llama-",
    "mistral-",
];

/// 이름으로 아는 회사(순수). 모르면 `None`. `회사/모델` 꼴은 끝 조각을, `[1m]` 같은 꼬리는 뗀 이름을 본다.
pub fn family(model: &str) -> Option<Family> {
    let name = model.trim().to_ascii_lowercase();
    let name = name.rsplit('/').next().unwrap_or_default();
    let name = name.split('[').next().unwrap_or_default();
    let head = |hs: &[&str]| hs.iter().any(|h| name.starts_with(h));
    // `us.anthropic.claude-…` 처럼 앞에 다른 말이 붙은 이름도 Claude 다. 다른 회사 머리보다 먼저 본다.
    if CLAUDE_ALIASES.contains(&name) || name.contains("claude") {
        Some(Family::Anthropic)
    } else if OPENAI_NAMES.contains(&name) || head(OPENAI_HEADS) {
        Some(Family::OpenAi)
    } else if head(OTHER_HEADS) {
        Some(Family::Other)
    } else {
        None
    }
}

/// 그 연결이 받는 모델의 회사(순수). 모르면 `None`.
pub fn accepts(row: &Row) -> Option<Family> {
    match row.kind.as_deref()? {
        "pool" => match row.pool_harness.as_deref()? {
            "claude-code" => Some(Family::Anthropic),
            "codex" => Some(Family::OpenAi),
            _ => None,
        },
        "key" => {
            if !matches!(row.harness.as_str(), "claude-code" | "codex")
                || !matches!(row.key_env.as_deref(), None | Some("{}" | "null"))
            {
                return None;
            }
            let url = row.base_url.as_deref()?.trim_end_matches('/');
            let is = |id: &str| {
                super::exec_key_enter::provider(id)
                    .is_some_and(|p| url.eq_ignore_ascii_case(p.base_url))
            };
            if is("anthropic") {
                Some(Family::Anthropic)
            } else if is("openai") {
                Some(Family::OpenAi)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// 그 스레드·에이전트에 정한 모델.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picks {
    pub agent_harness: String,
    pub agent_model: Option<String>,
    /// (하네스, 모델).
    pub thread: Option<(String, String)>,
    /// 스레드 모델을 어느 연결용으로 골랐나. 비면 연결을 모르는 옛 지정이다.
    pub thread_for: Option<String>,
    /// 스레드 모델을 에이전트 주인이 골랐나. 모르면 거짓이다.
    pub thread_by_owner: bool,
}

/// 그 줄로 돌면 쓸 모델(순수) — 이 연결용 스레드 모델 → 연결 줄의 모델 → 연결을 모르는 같은 하네스의 스레드 모델 → 기본 하네스면
/// 에이전트 모델([`super::lease_model::choose`] 의 차례). 다른 연결용으로 고른 스레드 모델은 보지 않는다.
fn model_for<'a>(row: &'a Row, picks: &'a Picks) -> Option<(&'a str, From)> {
    let some = |m: Option<&'a str>, from| m.filter(|m| !m.is_empty()).map(|m| (m, from));
    let thread = |here: bool| {
        let (h, m) = picks.thread.as_ref()?;
        let wanted = match picks.thread_for.as_deref() {
            Some(id) => here && row.id.as_deref() == Some(id),
            None => !here,
        };
        some(
            (wanted && *h == row.harness).then_some(m.as_str()),
            From::Thread,
        )
    };
    thread(true)
        .or_else(|| some(row.line_model.as_deref(), From::Line))
        .or_else(|| thread(false))
        .or_else(|| {
            let same = picks.agent_harness == row.harness;
            some(picks.agent_model.as_deref().filter(|_| same), From::Agent)
        })
}

/// 안 맞는 짝이면 그 모델(순수). 맞거나 모르면 `None`.
pub fn misfit(row: &Row, picks: &Picks) -> Option<Misfit> {
    if row.lacks_model() {
        return Some(Misfit {
            model: String::new(),
            from: From::Missing,
            holds_tier: false,
        });
    }
    let (model, from) = model_for(row, picks)?;
    (family(model)? != accepts(row)?).then(|| Misfit {
        model: model.to_owned(),
        from,
        holds_tier: from == From::Thread && !picks.thread_by_owner,
    })
}

const PICKS_SQL: &str = "select c.harness, c.model, t.harness, t.model, \
       coalesce(t.set_by = c.owner_account_id, false), t.credential_id::text from agent_config c \
     left join thread_agent_model t on t.agent_id = c.account_id and t.thread_root_id = $2::uuid \
     where c.account_id = $1::uuid";

type PicksRow = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
    Option<String>,
);

/// 정한 모델을 안쪽 저장점에서 읽는다. 못 읽으면 `None` — 짝을 모르는 것이라 아무 줄도 막지 않는다.
pub async fn load(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    thread_root_id: &str,
) -> sqlx::Result<Option<Picks>> {
    use sqlx::Connection as _;
    let mut sp = conn.begin().await?;
    let read: sqlx::Result<Option<PicksRow>> = sqlx::query_as(PICKS_SQL)
        .bind(agent_id)
        .bind(thread_root_id)
        .fetch_optional(&mut *sp)
        .await;
    match read {
        Ok(r) => {
            sp.commit().await?;
            Ok(r.map(|(h, m, th, tm, by_owner, for_id)| Picks {
                agent_harness: h.unwrap_or_else(|| "claude-code".to_owned()),
                agent_model: m,
                thread: th.zip(tm),
                thread_for: for_id,
                thread_by_owner: by_owner,
            }))
        }
        Err(e) => {
            sp.rollback().await?;
            eprintln!(
                "front: model picks read failed ({})",
                crate::db_trace::kind(&e)
            );
            Ok(None)
        }
    }
}

/// 실패 글의 본문(순수) — 어느 모델과 연결이 안 맞는지, 무엇을 고치면 되는지.
pub fn fail_body(connection: &str, m: &Misfit) -> String {
    if m.from == From::Missing {
        return format!(
            "(시작하지 않았습니다 — 「{}」 연결은 쓸 모델을 아직 고르지 않았고, 지금 대신 쓸 연결도 없습니다. \
             에이전트 설정의 「모델과 연결」에서 이 연결의 모델을 정한 뒤 다시 불러 주세요.)",
            super::cred_line::plain_label(connection),
        );
    }
    if m.holds_tier {
        return format!(
            "(시작하지 않았습니다 — 「{}」 연결은 {} 모델을 쓸 수 없습니다. 이 스레드에서 고른 모델을 바꾼 뒤 다시 불러 주세요. \
             다음 단계의 연결로 넘어가는 모델은 에이전트 책임자만 고를 수 있습니다.)",
            super::cred_line::plain_label(connection),
            super::cred_line::plain_label(&m.model),
        );
    }
    let fix = match m.from {
        From::Line => "그 연결에 정한 모델을",
        // 위에서 답했다.
        From::Missing => "이 연결의 모델을",
        From::Thread => "이 스레드에서 고른 모델을",
        From::Agent => "에이전트 설정의 모델을",
    };
    format!(
        "(시작하지 않았습니다 — 「{}」 연결은 {} 모델을 쓸 수 없고, 지금 대신 쓸 연결도 없습니다. \
         {fix} 이 연결에 맞는 것으로 바꾸거나, 그 모델을 쓸 수 있는 연결을 더한 뒤 다시 불러 주세요.)",
        super::cred_line::plain_label(connection),
        super::cred_line::plain_label(&m.model),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: &str, harness: &str) -> Row {
        Row {
            source: None,
            id: Some("c".into()),
            kind: Some(kind.into()),
            harness: harness.into(),
            configured: true,
            harness_ok: true,
            allowed: true,
            operator_id: None,
            operator_live: true,
            pool_harness: (kind == "pool").then(|| harness.into()),
            pool_name: None,
            base_url: None,
            secret_id: None,
            line_model: None,
            needs_model: false,
            key_env: None,
            key_command: None,
            key_device: true,
            channel: None,
        }
    }

    fn key(harness: &str, url: &str) -> Row {
        Row {
            base_url: Some(url.into()),
            ..row("key", harness)
        }
    }

    fn agent(harness: &str, model: &str) -> Picks {
        Picks {
            agent_harness: harness.into(),
            agent_model: Some(model.into()),
            thread: None,
            thread_for: None,
            thread_by_owner: false,
        }
    }

    #[test]
    fn known_names_and_unknown_names() {
        for m in [
            "opus",
            "Sonnet[1m]",
            "claude-opus-5-6",
            "us.anthropic.claude-x",
            "a/claude-x",
        ] {
            assert_eq!(family(m), Some(Family::Anthropic), "{m}");
        }
        for m in ["gpt-5", "o3", "o4-mini", "openai/gpt-5"] {
            assert_eq!(family(m), Some(Family::OpenAi), "{m}");
        }
        for m in ["glm-4.6", "GLM-4.6", "z-ai/glm-4.6", "qwen3-coder"] {
            assert_eq!(family(m), Some(Family::Other), "{m}");
        }
        for m in ["", "my-model", "default", "best", "o300", "ft:gpt-4o"] {
            assert_eq!(family(m), None, "{m}");
        }
    }

    #[test]
    fn only_a_certain_pair_is_a_misfit() {
        let bad = |r: &Row, p: &Picks| misfit(r, p).is_some();
        let glm = agent("claude-code", "glm-4.6");
        assert!(bad(&row("pool", "claude-code"), &glm));
        assert!(bad(&key("claude-code", "https://api.anthropic.com"), &glm));
        assert!(bad(&row("pool", "codex"), &agent("codex", "opus")));
        assert!(!bad(&row("pool", "codex"), &agent("codex", "gpt-5")));
        assert!(!bad(
            &row("pool", "claude-code"),
            &agent("claude-code", "opus")
        ));
        // 모르는 연결 — 직접 정한 주소, 기기 로그인, 추가 설정이 붙은 키, 여러 회사 모델을 받는 AI 도구.
        assert!(!bad(&key("claude-code", "https://llm.example.com"), &glm));
        assert!(!bad(
            &key("claude-code", "https://api.anthropic.com.example.com"),
            &glm
        ));
        assert!(!bad(&row("local", "claude-code"), &glm));
        let mut with_env = key("claude-code", "https://api.anthropic.com");
        with_env.key_env = Some(r#"{"A":"sealed"}"#.into());
        assert!(!bad(&with_env, &glm));
        assert!(!bad(
            &row("pool", "opencode"),
            &agent("opencode", "glm-4.6")
        ));
        // 모르는 모델, 모델 없음.
        assert!(!bad(
            &row("pool", "claude-code"),
            &agent("claude-code", "my-model")
        ));
        assert!(!bad(&row("pool", "claude-code"), &Picks::default()));
    }

    #[test]
    fn model_order_is_the_lease_order() {
        let mut p = agent("claude-code", "glm-4.6");
        let pool = row("pool", "claude-code");
        assert_eq!(misfit(&pool, &p).unwrap().from, From::Agent);
        p.thread = Some(("claude-code".into(), "opus".into()));
        assert_eq!(
            misfit(&pool, &p),
            None,
            "스레드 모델이 에이전트 모델을 이긴다"
        );
        // 주인이 아닌 사람의 스레드 모델만 단계를 붙든다.
        p.thread = Some(("claude-code".into(), "glm-4.6".into()));
        assert!(misfit(&pool, &p).unwrap().holds_tier);
        p.thread_by_owner = true;
        assert!(!misfit(&pool, &p).unwrap().holds_tier);
        p.thread_by_owner = false;
        p.thread = Some(("codex".into(), "gpt-5".into()));
        assert_eq!(
            misfit(&pool, &p).unwrap().from,
            From::Agent,
            "다른 하네스의 스레드 모델은 안 본다"
        );
        assert!(!misfit(&pool, &p).unwrap().holds_tier);
        // 기본 하네스가 아닌 줄에는 에이전트 모델이 안 실린다.
        assert_eq!(
            misfit(&row("pool", "codex"), &agent("claude-code", "opus")),
            None
        );
        let mut k = key("claude-code", "https://api.anthropic.com");
        k.line_model = Some("opus".into());
        assert_eq!(
            misfit(&k, &agent("claude-code", "glm-4.6")),
            None,
            "연결 줄의 모델이 먼저다"
        );
        // 연결을 모르는 스레드 모델은 줄 모델 뒤, 이 연결용으로 고른 것은 앞, 다른 연결용은 안 본다.
        let mut p = agent("claude-code", "opus");
        p.thread = Some(("claude-code".into(), "glm-4.6".into()));
        assert_eq!(misfit(&k, &p), None);
        p.thread_for = Some("c".into());
        let m = misfit(&k, &p).unwrap();
        assert_eq!((m.from, m.holds_tier), (From::Thread, true));
        p.thread_for = Some("other".into());
        assert_eq!(misfit(&k, &p), None);
        assert_eq!(
            misfit(&row("pool", "claude-code"), &p),
            None,
            "에이전트 모델"
        );
        // 모델을 골라야 하는 줄은 이 연결용 모델이 있어야 산다. 주소를 모르는 키라도 비켜 간다.
        let mut n = key("claude-code", "https://llm.example.com");
        n.needs_model = true;
        let m = misfit(&n, &p).unwrap();
        assert_eq!(m.from, From::Missing);
        assert!(fail_body("k", &m).contains("에이전트 설정의 「모델과 연결」에서"));
        n.line_model = Some("m".into());
        assert_eq!(misfit(&n, &p), None);
    }
}
