//! 에이전트가 **새로 돌 수 있게 된 기기**를 책임자에게 알린다 — 도는 기기를 「쓰는 차례」의 줄에서 정할 때([`super::run_device::on`])만.
//!
//! 기기를 따로 고르지 않으므로, 풀이 다른 컴퓨터에 생기거나 줄을 넣는 것만으로 도는 기기가 늘고 거기서 비밀도 열린다. 그 사실을 사람이 알게 한다.
//!
//! - 무엇: 풀·키·로그인 줄 어느 것으로든 새로 돌 수 있게 된 기기. 뺐다가 다시 들어온 기기도 새것이다. 로그인이 풀렸다 돌아온 것은 아니다
//!   (줄의 근거가 그대로다 — [`settle`]).
//! - 견주는 것: `agent_run_device_known`(migration 338)에 적은 앞 기기. 줄이 없는 에이전트는 적기만 하고 알리지 않는다. 켠 서버는 기동할 때
//!   모두 적어 둔다([`SEED_SQL`]) — 그래서 켜는 순간에는 알림이 없다. 새로 만든 에이전트의 처음 기기도 알리지 않는다.
//! - 받는 곳: 책임자와 그 에이전트의 DM. 에이전트 이름의 시스템 줄이고, 기기마다 한 줄이다.
//! - 본문: 기기 이름, 거기서 돌게 만든 연결([`CONNECTIONS_SQL`]), **그 기기에서 열리는 비밀 이름**([`SECRETS_SQL`]). 책임자의 비밀만 이름을 적고 다른 사람의 것은 수만 적는다.
//!   실행 키로 넣은 비밀은 적지 않는다 — 사람이 고른 기기에서만 열리고, 그 기기는 이미 근거가 있는 기기다.
//! - 때: 줄·풀·로그인·키가 바뀌어 정의를 보내는 자리([`super::agent_disable::push_lines`])와 [`EVERY`] 마다. 뒤의 것은 놓친 것을 줍는다.
//! - 순서: 글을 먼저 쓰고 기기를 적는다. 사이에 실패하면 다음에 같은 멱등 열쇠로 다시 쓰므로 빠지지도 겹치지도 않는다.
//! - 권한이 없으면 `main.rs` 가 켜지 않는다. 도는 기기 판정은 이 알림과 상관없이 돈다.
use super::msg_post::{Origin, Outcome, PostBody, PostState, channel_is_dm, post_in_tx};
use serde_json::{Map, Value, json};
use std::sync::OnceLock;
use std::time::Duration;

/// 알림이 더 읽고 쓰는 것 — 도는 기기 셈·DM·글 쓰기 칸은 각자의 검사가 본다.
pub const NOTICE_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_run_device_known", "SELECT"),
    ("agent_run_device_known", "INSERT"),
    ("agent_run_device_known", "UPDATE"),
    ("operator.name", "SELECT"),
    ("secret", "SELECT"),
    ("secret_grant", "SELECT"),
];

const EVERY: Duration = Duration::from_secs(600);
/// 본문에 싣는 기기 이름의 상한(UTF-16 단위).
const NAME_MAX: usize = 80;
/// 번역 인자 하나의 상한 — 비밀 이름이 이보다 길면 번역에는 수만 싣는다. 본문과 `meta.runDevice.secrets` 에는 이름을 모두 둔다.
const I18N_MAX_ARG: usize = 200;

/// 견줄 것이 없는 에이전트를 모두 지금 기기로 적는다. 꺼 둔 에이전트는 지금 도는 기기가 없으므로 빈 목록이다 — 켜면 기기마다 알린다.
pub const SEED_SQL: &str = concat!(
    "insert into agent_run_device_known (agent_id, devices) ",
    super::run_device::run_device_ctes!("true"),
    " select a.id, coalesce(array_agg(distinct b.operator_id) filter (where b.awake), '{}') \
        from account a left join basis b on b.agent_id = a.id \
       where a.kind = 'agent' and a.deleted_at is null group by a.id \
      on conflict (agent_id) do nothing"
);

/// 에이전트(`$1`)의 책임자·이름과 (돌 수 있는 기기, 근거가 있는 기기). 꺼졌거나 지운 에이전트는 0줄이다.
pub const NOW_SQL: &str = concat!(
    super::run_device::run_device_ctes!("a.id = $1::uuid"),
    " select ag.owner::text, (select a.handle from account a where a.id = ag.id), \
             coalesce(array_agg(distinct b.operator_id::text) filter (where b.awake), '{}'), \
             coalesce(array_agg(distinct b.operator_id::text) filter (where b.operator_id is not null), '{}') \
        from ag left join basis b on b.agent_id = ag.id group by ag.id, ag.owner"
);

/// 적은 것에 없는 기기에서 돌 수 있거나, 적은 기기의 근거가 없어진 에이전트.
pub const CHANGED_SQL: &str = concat!(
    super::run_device::run_device_ctes!("true"),
    ", cur as ( \
       select ag.id, coalesce(array_agg(distinct b.operator_id) filter (where b.awake), '{}') as awake, \
              coalesce(array_agg(distinct b.operator_id) filter (where b.operator_id is not null), '{}') as based \
         from ag left join basis b on b.agent_id = ag.id group by ag.id \
     ) \
     select cur.id::text from cur left join agent_run_device_known k on k.agent_id = cur.id \
      where k.agent_id is null or not (cur.awake <@ k.devices) or not (k.devices <@ cur.based) order by 1"
);

const LOCK_SQL: &str =
    "select pg_advisory_xact_lock(hashtextextended('run-device-notice:' || lower($1::text), 0))";
const KNOWN_SQL: &str =
    "select devices::text[], rev from agent_run_device_known where agent_id = $1::uuid";
const SAVE_SQL: &str = "insert into agent_run_device_known (agent_id, devices, rev) values ($1::uuid, $2::text[]::uuid[], $3) \
     on conflict (agent_id) do update set devices = excluded.devices, rev = excluded.rev, updated_at = now()";
const DEVICE_NAME_SQL: &str = "select name from operator where id = $1::uuid";

/// 에이전트(`$1`)가 기기(`$2`)에서 돌 때 열리는 비밀 — (이름, 책임자(`$3`)의 것인가). 거르개는 꺼내기 판정과 같다: 기기에 묶인 허락은 그
/// 기기만, 기기를 고르지 않은 허락은 비밀 주인의 기기만([`super::secret_device::allows`]). 채널은 가리지 않는다(어느 채널에서든 열리면 적는다).
pub const SECRETS_SQL: &str = "select s.name, bool_or(s.owner_account_id = $3::uuid) \
       from secret_grant g join secret s on s.id = g.secret_id join operator o on o.id = $2::uuid \
      where g.agent_id = $1::uuid and g.suspended_at is null and not s.exec_entered \
        and (s.expires_at is null or s.expires_at > now()) \
        and (g.operator_id = o.id or (g.operator_id is null and s.owner_account_id = o.owner_account_id)) \
      group by s.name order by s.name";

/// 에이전트(`$1`)가 기기(`$2`)에서 돌 수 있는 근거인 연결 — (종류, 이름, 풀 이름, AI 도구). AI 도구는 하나로 정해진 연결만 있다. 연결을 정하지 않은 에이전트는 0줄이다.
pub const CONNECTIONS_SQL: &str = concat!(
    super::run_device::run_device_ctes!("a.id = $1::uuid"),
    " select distinct c.kind, c.name, c.pool_name, case when cardinality(c.harnesses) = 1 then c.harnesses[1] end \
        from basis b join exec_credential c on c.id = b.cred_id \
       where b.operator_id = $2::uuid and b.awake order by 1, 2, 3, 4"
);

static POST: OnceLock<PostState> = OnceLock::new();

/// 켠다 — 견줄 것을 먼저 적고, 못 적으면 켜지 않는다. 그 뒤 [`EVERY`] 마다 놓친 것을 줍는다.
pub async fn enable(post: PostState) -> sqlx::Result<()> {
    sqlx::query(SEED_SQL).execute(&post.write).await?;
    if POST.set(post).is_ok() {
        tokio::spawn(async {
            loop {
                if let Some(post) = POST.get()
                    && let Err(e) = sweep(post).await
                {
                    log("sweep", &e);
                }
                tokio::time::sleep(EVERY).await;
            }
        });
    }
    Ok(())
}

fn log(what: &str, e: &sqlx::Error) {
    eprintln!(
        "core: run device notice {what} failed ({})",
        crate::db_trace::kind(e)
    );
}

/// 이 에이전트의 줄이 바뀌었을 수 있다 — 기다리지 않는다. 꺼져 있으면 아무것도 안 한다.
pub(super) fn check_soon(agent: &str) {
    let (Some(post), Ok(rt)) = (POST.get(), tokio::runtime::Handle::try_current()) else {
        return;
    };
    let agent = agent.to_owned();
    rt.spawn(async move {
        if let Err(e) = check(post, &agent).await {
            log("check", &e);
        }
    });
}

/// 적은 것과 달라진 에이전트를 모두 본다. 하나가 실패해도 나머지는 본다.
pub async fn sweep(post: &PostState) -> sqlx::Result<()> {
    let agents: Vec<String> = sqlx::query_scalar(CHANGED_SQL)
        .fetch_all(&post.write)
        .await?;
    for a in agents {
        if let Err(e) = check(post, &a).await {
            log("check", &e);
        }
    }
    Ok(())
}

/// (알릴 기기, 새로 적을 기기)(순수). 적은 기기는 근거가 있는 동안 남긴다 — 로그인이 풀린 것은 빠진 것이 아니다.
pub fn settle(known: &[String], awake: &[String], based: &[String]) -> (Vec<String>, Vec<String>) {
    let new: Vec<String> = awake
        .iter()
        .filter(|d| !known.contains(d))
        .cloned()
        .collect();
    let mut keep: Vec<String> = known
        .iter()
        .filter(|d| based.contains(d))
        .cloned()
        .collect();
    keep.extend(new.iter().cloned());
    keep.sort();
    (new, keep)
}

/// 같은 알림의 되풀이를 막는 열쇠 — `rev` 가 오르므로 다시 들어온 기기는 새 열쇠다.
pub fn idem_key(device: &str, rev: i32) -> String {
    format!("run-device:{device}:{rev}")
}

/// 사람이 붙인 글자를 본문에 실을 꼴로 — 줄바꿈을 걷고 `@` 를 무력화하고 자른다.
fn plain(s: &str) -> String {
    let one: String = s
        .chars()
        .map(|c| match c {
            '@' => '＠',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    super::api_results::js_slice(one.trim(), NAME_MAX)
}

/// 알림에 적는 연결 하나. `name` 이 없으면 종류로만 부른다.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Connection {
    pub kind: String,
    pub name: Option<String>,
    /// AI 도구의 이름 — 종류와 이름만으로는 갈리지 않는 연결에만 있다([`tell_apart`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
}

/// 연결을 「쓰는 차례」 화면과 같은 이름으로 부른다(순수, 데스크톱 `lib/execLineName.ts`). 서버가 지은 이름이면 풀 이름이나 주소로 바꾸고,
/// 기기 로그인이면 비운다 — 기기 이름은 알림에 이미 있다. 사람이 붙인 이름은 그대로 둔다.
pub fn connection(kind: &str, name: &str, pool: Option<&str>) -> Connection {
    let tagged = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
    let auto = |word: &str| {
        let mut w = name.split(' ');
        w.next().is_some_and(|h| !h.is_empty())
            && w.next() == Some(word)
            && w.next().is_some_and(|t| tagged(t, 6))
            && w.next().is_none()
    };
    let shown = match kind {
        "pool" if auto("pool") => pool,
        "local" if auto("login") => None,
        "key" => name
            .strip_prefix("API key · ")
            .and_then(|r| r.rsplit_once(" · "))
            .filter(|(_, t)| tagged(t, 8))
            .map(|(address, _)| address)
            .or(Some(name)),
        _ => Some(name),
    };
    Connection {
        kind: kind.to_owned(),
        name: shown.map(plain).filter(|n| !n.is_empty()),
        tool: None,
    }
}

/// AI 도구를 「쓰는 차례」의 칩과 같은 이름으로 부른다(데스크톱 `serviceName`). 상표라 번역하지 않는다.
fn tool_name(harness: &str) -> String {
    match harness {
        "claude-code" => "Claude".to_owned(),
        "codex" => "ChatGPT".to_owned(),
        "opencode" => "OpenCode".to_owned(),
        "kilo" => "Kilo".to_owned(),
        "pi" => "Pi".to_owned(),
        "omp" => "OMP".to_owned(),
        other => plain(other),
    }
}

/// 종류와 이름이 같고 AI 도구가 다른 연결이 또 있으면 AI 도구 이름을 붙인다(순수). 나머지는 그대로다.
pub fn tell_apart(connections: Vec<(Connection, Option<String>)>) -> Vec<Connection> {
    connections
        .iter()
        .map(|(c, harness)| {
            let twin = connections
                .iter()
                .any(|(o, h)| o.kind == c.kind && o.name == c.name && h != harness);
            Connection {
                tool: harness.as_deref().filter(|_| twin).map(tool_name),
                ..c.clone()
            }
        })
        .collect()
}

/// 본문의 연결 조각 — 적을 연결이 없으면 빈 글이다.
fn via(connections: &[Connection]) -> String {
    if connections.is_empty() {
        return String::new();
    }
    let all: Vec<String> = connections
        .iter()
        .map(|c| {
            let kind = match c.kind.as_str() {
                "pool" => "구독",
                "key" => "API 키",
                _ => "기기 로그인",
            };
            let name = c.name.as_ref().map(|n| format!(" 「{n}」"));
            let tool = c.tool.as_ref().map(|t| format!(" ({t})"));
            format!(
                "{kind}{}{}",
                name.unwrap_or_default(),
                tool.unwrap_or_default()
            )
        })
        .collect();
    format!(" · 돌게 만든 연결: {}", all.join(", "))
}

/// 본문과 meta(순수). `secrets` 는 책임자의 비밀 이름, `others` 는 다른 사람이 허락한 비밀의 수다.
pub fn notice_line(
    agent: &str,
    handle: &str,
    device: &str,
    device_name: &str,
    connections: &[Connection],
    secrets: &[String],
    others: usize,
) -> (String, Map<String, Value>) {
    let name = plain(device_name);
    let names = secrets.join(", ");
    let opens = match (secrets.is_empty(), others) {
        (true, 0) => "그 기기에서 열리는 비밀은 없다".to_owned(),
        (false, 0) => format!("그 기기에서 열리는 비밀: {names}"),
        (true, n) => format!("그 기기에서 열리는 비밀: 다른 사람이 허락한 것 {n}개"),
        (false, n) => format!("그 기기에서 열리는 비밀: {names}, 다른 사람이 허락한 것 {n}개"),
    };
    let via = via(connections);
    let body = format!(
        "🖥️ 이제 {handle} 에이전트가 기기 「{name}」에서도 돌 수 있다{via} · {opens} · 멈추려면 에이전트 설정의 「쓰는 차례」에서 이 기기에 있는 연결을 뺀다. 구독은 다른 기기에서도 함께 빠지고, API 키는 「기기 고르기」에서 이 기기만 뺄 수 있다"
    );
    let long = names.encode_utf16().count() > I18N_MAX_ARG;
    let key = match (secrets.is_empty(), others) {
        (true, 0) => "system.runDevice.added",
        (false, 0) if long => "system.runDevice.addedManySecrets",
        (false, 0) => "system.runDevice.addedSecrets",
        (true, _) => "system.runDevice.addedOthers",
        (false, _) if long => "system.runDevice.addedManySecretsOthers",
        (false, _) => "system.runDevice.addedSecretsOthers",
    };
    let mut args = json!({ "agentId": agent, "operatorName": name });
    if long {
        args["count"] = json!(secrets.len().to_string());
    } else if !secrets.is_empty() {
        args["secrets"] = json!(names);
    }
    if others > 0 {
        args["others"] = json!(others.to_string());
    }
    let mut meta = Map::new();
    meta.insert(
        "runDevice".into(),
        json!({ "agentId": agent, "operatorId": device, "connections": connections, "secrets": secrets, "otherSecrets": others }),
    );
    meta.insert("i18n".into(), json!({ "key": key, "args": args }));
    (body, meta)
}

/// [`NOW_SQL`] 한 줄 — 책임자, 이름, 돌 수 있는 기기, 근거가 있는 기기.
type Now = (Option<String>, String, Vec<String>, Vec<String>);

/// 한 프로세스의 알림은 한 번에 하나 — 잠금을 쥔 연결과 글 쓰기 연결, 둘만 쓴다.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 에이전트 하나를 견줘 새 기기를 알리고 지금 기기를 적는다.
pub async fn check(post: &PostState, agent: &str) -> sqlx::Result<()> {
    let _one = ONE_AT_A_TIME.lock().await;
    // 견주기·적기를 줄 세우는 트랜잭션 — 글은 `post_in_tx` 가 제 트랜잭션으로 쓰고, 기기는 그 뒤에 적는다.
    let mut held = post.write.begin().await?;
    sqlx::query(LOCK_SQL)
        .bind(agent)
        .execute(&mut *held)
        .await?;
    let now: Option<Now> = sqlx::query_as(NOW_SQL)
        .bind(agent)
        .fetch_optional(&mut *held)
        .await?;
    // 꺼 둔 에이전트는 적은 것을 그대로 둔다 — 다시 켰을 때 있던 기기를 새것으로 알리지 않게.
    let Some((owner, handle, awake, based)) = now else {
        return held.commit().await;
    };
    let known: Option<(Vec<String>, i32)> = sqlx::query_as(KNOWN_SQL)
        .bind(agent)
        .fetch_optional(&mut *held)
        .await?;
    let first = known.is_none();
    let (known, rev) = known.unwrap_or_default();
    let (new, keep) = settle(&known, &awake, &based);
    if !first && new.is_empty() && keep.len() == known.len() {
        return held.commit().await;
    }
    let mut next = rev;
    if let (false, false, Some(owner)) = (first, new.is_empty(), owner.as_deref()) {
        next += 1;
        for device in &new {
            let name: String = sqlx::query_scalar(DEVICE_NAME_SQL)
                .bind(device)
                .fetch_one(&mut *held)
                .await?;
            let opens: Vec<(String, bool)> = sqlx::query_as(SECRETS_SQL)
                .bind(agent)
                .bind(device)
                .bind(owner)
                .fetch_all(&mut *held)
                .await?;
            let through: Vec<(String, String, Option<String>, Option<String>)> =
                sqlx::query_as(CONNECTIONS_SQL)
                    .bind(agent)
                    .bind(device)
                    .fetch_all(&mut *held)
                    .await?;
            let through = through
                .into_iter()
                .map(|(kind, name, pool, tool)| (connection(&kind, &name, pool.as_deref()), tool))
                .collect();
            let through = tell_apart(through);
            let others = opens.iter().filter(|(_, mine)| !mine).count();
            let mine: Vec<String> = opens
                .into_iter()
                .filter_map(|(n, mine)| mine.then_some(n))
                .collect();
            let line = notice_line(agent, &handle, device, &name, &through, &mine, others);
            tell(post, agent, owner, &idem_key(device, next), line).await?;
        }
    }
    sqlx::query(SAVE_SQL)
        .bind(agent)
        .bind(&keep)
        .bind(next)
        .execute(&mut *held)
        .await?;
    held.commit().await
}

async fn tell(
    post: &PostState,
    agent: &str,
    owner: &str,
    key: &str,
    (body, meta): (String, Map<String, Value>),
) -> sqlx::Result<()> {
    let dm = super::decide_owner_notice::get_or_create_dm(&post.write, agent, owner).await?;
    let audience = super::audience::audience_for(&post.write, &dm)
        .await?
        .to_json();
    let is_dm = channel_is_dm(&post.write, &dm).await?;
    let input = PostBody {
        body,
        attachment_ids: Vec::new(),
        thread_root: None,
        also_in_channel: false,
    };
    let origin = Origin {
        ui: None,
        meta,
        system: true,
        server_notice: true,
        no_mentions: true,
        ..Origin::default()
    };
    let out = post_in_tx(
        post,
        &dm,
        agent,
        true,
        &input,
        Some(key),
        &audience,
        is_dm,
        &origin,
    )
    .await?;
    // 못 쓴 것을 알린 것으로 적지 않는다 — 다음 회차가 다시 한다.
    match out {
        Outcome::Posted { .. } | Outcome::Replayed(_) => Ok(()),
        _ => Err(sqlx::Error::Protocol("notice not posted".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: &[&str]) -> Vec<String> {
        x.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_device_is_new_until_its_basis_is_gone() {
        assert_eq!(
            settle(&v(&["a"]), &v(&["a", "b"]), &v(&["a", "b"])),
            (v(&["b"]), v(&["a", "b"]))
        );
        // 로그인이 풀린 기기는 남긴다 — 돌아와도 새것이 아니다.
        assert_eq!(
            settle(&v(&["a", "b"]), &v(&["a"]), &v(&["a", "b"])),
            (v(&[]), v(&["a", "b"]))
        );
        // 근거가 없어진 기기는 지운다 — 다시 들어오면 새것이다.
        assert_eq!(
            settle(&v(&["a", "b"]), &v(&["a"]), &v(&["a"])),
            (v(&[]), v(&["a"]))
        );
        assert_ne!(idem_key("b", 1), idem_key("b", 2));
        // 로그인이 풀린 채 생긴 기기는 돌 수 있게 된 때 알린다.
        assert_eq!(settle(&[], &[], &v(&["a"])), (v(&[]), v(&[])));
    }

    #[test]
    fn the_line_names_the_secrets_and_only_counts_others() {
        let (body, meta) = notice_line("id", "bot", "op", "@mac\n1", &[], &v(&["k1", "k2"]), 2);
        assert!(body.contains("「＠mac 1」") && body.contains("k1, k2, 다른 사람이 허락한 것 2개"));
        assert_eq!(meta["i18n"]["key"], "system.runDevice.addedSecretsOthers");
        assert_eq!(meta["i18n"]["args"]["secrets"], "k1, k2");
        assert_eq!(meta["i18n"]["args"]["others"], "2");
        for (s, n, key) in [
            (v(&[]), 0, "system.runDevice.added"),
            (v(&["k"]), 0, "system.runDevice.addedSecrets"),
            (v(&[]), 1, "system.runDevice.addedOthers"),
        ] {
            assert_eq!(
                notice_line("id", "b", "op", "m", &[], &s, n).1["i18n"]["key"],
                key
            );
        }
    }

    #[test]
    fn long_secret_lists_are_counted_in_the_translation_only() {
        let many: Vec<String> = (0..60).map(|i| format!("secret-{i}")).collect();
        for (others, key) in [(0, "addedManySecrets"), (3, "addedManySecretsOthers")] {
            let (body, meta) = notice_line("id", "bot", "op", "mac", &[], &many, others);
            assert!(body.contains("secret-59"));
            assert_eq!(meta["runDevice"]["secrets"][59], "secret-59");
            let args = &meta["i18n"]["args"];
            assert_eq!(meta["i18n"]["key"], format!("system.runDevice.{key}"));
            assert_eq!(args["count"], "60");
            assert!(args.get("secrets").is_none());
            assert_eq!(args.get("others").is_some(), others > 0);
        }
    }

    #[test]
    fn the_line_names_the_connections_as_the_settings_do() {
        let named = |kind: &str, name: &str, pool: Option<&str>| connection(kind, name, pool).name;
        for (kind, name, pool, want) in [
            (
                "pool",
                "claude-code pool 60797c",
                Some("work"),
                Some("work"),
            ),
            ("pool", "claude-code pool 60797c", None, None),
            ("pool", "my pool", Some("work"), Some("my pool")),
            (
                "key",
                "API key · api.example.com · 0123abcd",
                None,
                Some("api.example.com"),
            ),
            ("key", "team @key", None, Some("team ＠key")),
            ("local", "claude-code login 60797c", None, None),
            ("local", "laptop", None, Some("laptop")),
        ] {
            assert_eq!(named(kind, name, pool).as_deref(), want, "{kind} {name}");
        }
        let all = [
            connection("pool", "claude-code pool 60797c", Some("work")),
            connection("local", "claude-code login 60797c", None),
        ];
        let (body, meta) = notice_line("id", "bot", "op", "mac", &all, &[], 0);
        assert!(body.contains("돌 수 있다 · 돌게 만든 연결: 구독 「work」, 기기 로그인 · 그 기기"));
        assert_eq!(
            meta["runDevice"]["connections"],
            json!([{ "kind": "pool", "name": "work" }, { "kind": "local", "name": null }])
        );
        // 종류와 이름이 같고 AI 도구가 다를 때만 AI 도구 이름을 붙인다.
        let pool = |name: &str, tool: &str| (connection("pool", name, None), Some(tool.to_owned()));
        let all = tell_apart(vec![
            pool("default", "claude-code"),
            pool("default", "codex"),
            pool("work", "codex"),
            pool("same", "codex"),
            pool("same", "codex"),
        ]);
        let (body, meta) = notice_line("id", "bot", "op", "mac", &all, &[], 0);
        assert!(body.contains(
            "연결: 구독 「default」 (Claude), 구독 「default」 (ChatGPT), 구독 「work」, 구독 「same」, 구독 「same」 ·"
        ));
        assert_eq!(
            meta["runDevice"]["connections"][1],
            json!({ "kind": "pool", "name": "default", "tool": "ChatGPT" })
        );
        // 연결을 정하지 않은 에이전트면 그 말이 없다.
        let (body, _) = notice_line("id", "bot", "op", "mac", &[], &[], 0);
        assert!(body.contains("돌 수 있다 · 그 기기"));
    }
}
