//! 설정을 맡은 에이전트의 스킬 만들기·고치기·켜고 끄기·지우기 — [`super::setting_apply`] 의 [`Job`] 안에서 돈다.
//!
//! - 스킬은 모든 에이전트의 지시가 된다. 그래서 바로 쓴 본문은 「사람이 아직 확인하지 않음」(`unconfirmed_at`, 332)으로 두고, **설정을 맡은
//!   에이전트에게는 사람이 마지막으로 확인한 본문만** 준다([`only_confirmed`]). 확인된 적이 없으면 주지 않는다. 나머지는 지금 본문을 받는다.
//! - 도구 사용을 허락하거나 명령을 돌릴 수 있는 본문([`grants_tools`])과 쓰기 검사에 걸린 본문은 부탁받은 턴이어도 카드로 간다.
//! - 카드에서 승인하면 그 카드가 본문 전부를 보인 것일 때만 확인한 것이 된다: 새로 만들기, 또는 확인된 본문에서 고치기.
//! - 덮이는 본문은 이전 판으로 남긴다([`keep_revision`]).
//! - 승인을 기다리는 제안은 사람이 정한다 — 켜거나 고쳐서 승인을 건너뛰지 못한다.
use super::content_scan::scan_write;
use super::msg_edit::MAX_MESSAGE_BODY_CHARS;
use super::setting_apply::{Job, Mode, Stop, no};
use super::setting_change::{Field, Kind};
use super::setting_judge::{Action, Basis, CardWhy};
use crate::lists::SKILL;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::sync::atomic::{AtomicBool, Ordering};

/// 내장 스킬의 이름 앞머리 — 워크스페이스 스킬이 쓰지 못한다.
const BUILTIN_PREFIX: &str = "harkroom-";
/// 스킬마다 남기는 이전 판 수.
const KEEP_REVISIONS: i64 = 20;

pub const PRIVILEGES: &[(&str, &str)] = &[
    ("workspace_skill", "SELECT"),
    ("workspace_skill", "UPDATE"),
    ("workspace_skill", "DELETE"),
    ("workspace_skill.slug", "INSERT"),
    ("workspace_skill.body", "INSERT"),
    ("workspace_skill.proposed_by", "INSERT"),
    ("workspace_skill_revision", "SELECT"),
    ("workspace_skill_revision", "INSERT"),
    ("workspace_skill_revision", "DELETE"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 쓰기 풀에 [`PRIVILEGES`] 가 다 있으면 부른다.
pub fn enable() {
    READY.store(true, Ordering::Release);
}

pub(crate) fn ready() -> bool {
    READY.load(Ordering::Acquire)
}

pub(super) fn slug_ok(s: &str) -> bool {
    (2..=40).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

pub(super) fn body_ok(s: &str) -> bool {
    (1..=MAX_MESSAGE_BODY_CHARS).contains(&s.encode_utf16().count())
}

fn blank(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// 하네스가 이 본문을 읽으며 도구를 허락하거나 명령을 돌릴 수 있나. 머리말은 `name`·`description` 한 줄짜리만 무해한 것으로 본다 —
/// 모르는 칸·이어지는 줄·닫히지 않은 머리말은 모두 그럴 수 있는 것으로 친다(러너의 `lane_safe_skill` 과 같은 기준).
fn grants_tools(body: &str) -> bool {
    // 본문의 !`명령` 과 ```! 블록은 하네스가 스킬을 펼치며 돌린다.
    if body.contains("!`") || body.contains("```!") {
        return true;
    }
    let text = body.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = text.trim_start_matches(blank).split('\n');
    if lines.next().map(|l| l.trim_matches(blank)) != Some("---") {
        return false;
    }
    for line in lines {
        if line == "---" {
            return false;
        }
        let plain = ["name:", "description:"].iter().any(|k| {
            line.strip_prefix(k)
                .is_some_and(|r| r.is_empty() || r.starts_with([' ', '\t']))
        });
        if !plain && !line.trim_matches(blank).is_empty() {
            return true;
        }
    }
    true
}

/// 이 본문이 사람을 거쳐야 하는 까닭과, 쓰기 검사에 걸린 이유.
fn weigh(body: &str) -> (Vec<CardWhy>, Option<String>) {
    let flag = scan_write(&[Some(body)]).map(|h| h.reason);
    let tools = grants_tools(body).then_some(CardWhy::SkillTools);
    let flagged = flag.is_some().then_some(CardWhy::SkillFlagged);
    (tools.into_iter().chain(flagged).collect(), flag)
}

/// 지금 본문을 `$2` 로 덮기 전에 이전 판으로 남긴다. 덮는 트랜잭션에서 부른다.
pub(crate) async fn keep_revision(
    conn: &mut PgConnection,
    slug: &str,
    next: &str,
) -> sqlx::Result<()> {
    let kept = sqlx::query(
        "insert into workspace_skill_revision (slug, body, written_by, written_at) \
         select slug, body, proposed_by, proposed_at from workspace_skill where slug = $1 and body <> $2 for update",
    )
    .bind(slug)
    .bind(next)
    .execute(&mut *conn)
    .await?;
    if kept.rows_affected() > 0 {
        sqlx::query(
            "delete from workspace_skill_revision where slug = $1 and id not in \
               (select id from workspace_skill_revision where slug = $1 order by id desc limit $2)",
        )
        .bind(slug)
        .bind(KEEP_REVISIONS)
        .execute(conn)
        .await?;
    }
    Ok(())
}

/// 이 에이전트에게는 사람이 확인한 본문만 줘야 하나 — 거두지 않은 지정이 있으면 그렇다. 확인되지 않은 본문이 하나도 없으면 묻지 않는다.
/// 지정을 읽지 못하면 그렇다고 본다.
pub(crate) async fn only_confirmed(pool: &PgPool, agent: &str) -> sqlx::Result<bool> {
    let any: bool = sqlx::query_scalar(
        "select exists (select 1 from workspace_skill where unconfirmed_at is not null)",
    )
    .fetch_one(pool)
    .await?;
    if !any {
        return Ok(false);
    }
    let chosen: sqlx::Result<bool> = sqlx::query_scalar(
        "select exists (select 1 from setting_delegate where agent_id = $1::uuid and revoked_at is null)",
    )
    .bind(agent)
    .fetch_one(pool)
    .await;
    Ok(chosen.unwrap_or_else(|e| {
        eprintln!(
            "core: skills: setting delegate unreadable ({}) — confirmed text only",
            crate::db_trace::kind(&e)
        );
        true
    }))
}

type CurRow = (String, bool, bool, bool, Option<String>);

const CUR_SQL: &str = "select body, approved_at is not null, disabled_at is null, unconfirmed_at is null, confirmed_body \
       from workspace_skill where slug = $1 for update";

/// `$3` 이 있으면 그 사람이 확인한 본문이 된다. 없으면 확인을 기다린다 — 마지막으로 확인된 본문으로 되돌린 것이면 기다릴 것이 없다.
const WRITE_SQL: &str = "update workspace_skill set body = $2, proposed_by = $4::uuid, proposed_at = now(), \
            approved_by = coalesce($3::uuid, approved_by), \
            flagged_at = case when $5::text is null then null else now() end, flag_reason = $5, \
            confirmed_body = case when $3 is not null or $2 = confirmed_body then null \
                                  when unconfirmed_at is null then body else confirmed_body end, \
            unconfirmed_at = case when $3 is not null or $2 = confirmed_body then null else now() end \
      where slug = $1";

fn field(name: &'static str, before: Value, after: Value) -> Field<'static> {
    Field {
        name,
        before,
        after,
    }
}

/// 앱의 스킬 화면이 다시 읽게 한다.
async fn announce(conn: &mut PgConnection, kind: &str, slug: &str) -> Result<(), Stop> {
    let row: Option<String> = sqlx::query_scalar(SKILL)
        .bind(slug)
        .fetch_optional(&mut *conn)
        .await?;
    let row = row.and_then(|r| serde_json::from_str::<Value>(&r).ok());
    crate::write::emit_event(conn, &json!({ "type": kind, "skill": row })).await?;
    Ok(())
}

/// 잠그고 읽은 스킬.
pub(super) struct Cur {
    pub(super) body: String,
    approved: bool,
    pub(super) on: bool,
    /// 지금 본문이 사람이 확인한 것인가.
    pub(super) confirmed: bool,
    /// 마지막으로 확인된 본문. 지금 본문이 확인된 것이면 비어 있다.
    pub(super) last: Option<String>,
}

pub(super) async fn load(conn: &mut PgConnection, slug: &str) -> sqlx::Result<Option<Cur>> {
    let row: Option<CurRow> = sqlx::query_as(CUR_SQL)
        .bind(slug)
        .fetch_optional(conn)
        .await?;
    Ok(row.map(|(body, approved, on, confirmed, last)| Cur {
        body,
        approved,
        on,
        confirmed,
        last,
    }))
}

/// 사람 `by` 가 옛 본문이나 켬·끔으로 되돌린다. 덮이는 본문은 이전 판으로 남는다. `read` 는 이 사람이 새 본문 전부를 봤나 — 아니면 지금 본문이나
/// 새 본문이 이미 확인된 것일 때만 확인된 채로 남는다.
pub(super) async fn put_back(
    conn: &mut PgConnection,
    slug: &str,
    cur: &Cur,
    by: &str,
    (body, on): (Option<&str>, Option<bool>),
    read: bool,
) -> Result<(), Stop> {
    if !cur.approved {
        return Err(no("skill_not_approved"));
    }
    if let Some(b) = body {
        keep_revision(conn, slug, b).await?;
        sqlx::query(WRITE_SQL)
            .bind(slug)
            .bind(b)
            .bind((read || cur.confirmed).then_some(by))
            .bind(by)
            .bind(weigh(b).1)
            .execute(&mut *conn)
            .await?;
    }
    if let Some(on) = on {
        sqlx::query(ENABLE_SQL)
            .bind(slug)
            .bind(on)
            .execute(&mut *conn)
            .await?;
    }
    let kind = match on.unwrap_or(cur.on) {
        true => "skill.approved",
        false => "skill.disabled",
    };
    announce(conn, kind, slug).await
}

const ENABLE_SQL: &str = "update workspace_skill set disabled_at = case when $2 then null else now() end where slug = $1";

impl Job<'_> {
    fn checked(&self, body: &str) -> Result<(), Stop> {
        // 저장된 비밀이 든 본문은 모든 에이전트에게 깔린다 — 견줄 수 없을 때도 쓰지 않는다.
        match self.veil.hides(&json!(body)) {
            true => Err(no("secret_in_value")),
            false => Ok(()),
        }
    }

    /// 방금 적은 변경의 카드 줄에, 승인하면 이 본문을 확인한 것이 된다고 표시한다.
    fn confirms(&mut self) {
        if let Some(last) = self.shown.last_mut() {
            last["confirmsSkill"] = json!(true);
        }
    }

    pub(super) async fn skill_create(
        &mut self,
        conn: &mut PgConnection,
        slug: &str,
        body: &str,
    ) -> Result<(), Stop> {
        if !ready() {
            return Err(no("skill_change_unavailable"));
        }
        if slug.starts_with(BUILTIN_PREFIX) {
            return Err(no("reserved_slug"));
        }
        let (why, flag) = weigh(body);
        let basis = self.may(conn, Action::SkillCreate { why: &why }).await?;
        self.checked(body)?;
        let made = sqlx::query(
            "insert into workspace_skill (slug, body, proposed_by) values ($1, $2, $3::uuid) on conflict (slug) do nothing",
        )
        .bind(slug)
        .bind(body)
        .bind(&basis.agent)
        .execute(&mut *conn)
        .await?;
        if made.rows_affected() == 0 {
            return Err(no("slug_taken"));
        }
        let by = self.approver();
        sqlx::query(
            "update workspace_skill set approved_at = now(), approved_by = $2::uuid, \
                    unconfirmed_at = case when $2 is null then now() end, \
                    flagged_at = case when $3::text is null then null else now() end, flag_reason = $3 \
              where slug = $1",
        )
        .bind(slug)
        .bind(&by)
        .bind(&flag)
        .execute(&mut *conn)
        .await?;
        let fields = vec![
            field("body", Value::Null, json!(body)),
            field("enabled", Value::Null, json!(true)),
        ];
        let target = (Kind::Skill, slug, slug);
        self.write(conn, &basis, "skill.created", target, fields)
            .await?;
        self.confirms();
        announce(conn, "skill.approved", slug).await
    }

    /// 카드를 승인한 사람. 돌려 볼 때도 승인할 사람으로 쓴다 — 한 부름에서 두 번 고치면 둘째가 읽는 값이 해시에 든다.
    fn approver(&self) -> Option<String> {
        match &self.mode {
            Mode::Direct => None,
            Mode::Preview | Mode::Approved(_) => self.basis.as_ref().map(|b| b.granted_by.clone()),
        }
    }

    /// 판정한 뒤 잠그고 읽는다. 카드는 바뀔 칸만 보이므로 지금 값 전부를 해시에 넣는다.
    async fn skill(
        &mut self,
        conn: &mut PgConnection,
        slug: &str,
        action: Action<'_>,
    ) -> Result<(Basis, Cur), Stop> {
        if !ready() {
            return Err(no("skill_change_unavailable"));
        }
        let basis = self.may(conn, action).await?;
        let cur = load(conn, slug).await?.ok_or_else(|| no("not_found"))?;
        self.seen.push(json!([
            slug,
            cur.body,
            cur.approved,
            cur.on,
            cur.confirmed,
            cur.last
        ]));
        Ok((basis, cur))
    }

    pub(super) async fn skill_update(
        &mut self,
        conn: &mut PgConnection,
        slug: &str,
        body: Option<&str>,
        enabled: Option<bool>,
    ) -> Result<(), Stop> {
        let (why, flag) = body.map(weigh).unwrap_or_default();
        let act = Action::SkillEdit { slug, why: &why };
        let (basis, cur) = self.skill(conn, slug, act).await?;
        if !cur.approved {
            return Err(no("skill_not_approved"));
        }
        let body = body.filter(|b| *b != cur.body);
        let enabled = enabled.filter(|e| *e != cur.on);
        if body.is_none() && enabled.is_none() {
            return Ok(());
        }
        // 카드는 바뀐 줄만 보인다 — 확인되지 않은 본문에서 고친 것이면 승인한 사람이 나머지를 본 것이 아니다.
        let confirms = body.is_some() && cur.confirmed;
        let mut fields = Vec::new();
        if let Some(b) = body {
            self.checked(b)?;
            keep_revision(conn, slug, b).await?;
            sqlx::query(WRITE_SQL)
                .bind(slug)
                .bind(b)
                .bind(self.approver().filter(|_| confirms))
                .bind(&basis.agent)
                .bind(&flag)
                .execute(&mut *conn)
                .await?;
            fields.push(field("body", json!(cur.body), json!(b)));
        }
        if let Some(on) = enabled {
            sqlx::query(ENABLE_SQL)
                .bind(slug)
                .bind(on)
                .execute(&mut *conn)
                .await?;
            fields.push(field("enabled", json!(cur.on), json!(on)));
        }
        let target = (Kind::Skill, slug, slug);
        self.write(conn, &basis, "skill.updated", target, fields)
            .await?;
        if confirms {
            self.confirms();
        }
        let kind = match enabled.unwrap_or(cur.on) {
            true => "skill.approved",
            false => "skill.disabled",
        };
        announce(conn, kind, slug).await
    }

    pub(super) async fn skill_delete(
        &mut self,
        conn: &mut PgConnection,
        slug: &str,
    ) -> Result<(), Stop> {
        let (basis, cur) = self.skill(conn, slug, Action::SkillDelete { slug }).await?;
        // 지운 뒤에는 읽을 줄이 없다.
        announce(conn, "skill.disabled", slug).await?;
        sqlx::query("delete from workspace_skill where slug = $1")
            .bind(slug)
            .execute(&mut *conn)
            .await?;
        let fields = vec![
            field("deleted", json!(false), json!(true)),
            field("body", json!(cur.body), Value::Null),
        ];
        let target = (Kind::Skill, slug, slug);
        self.write(conn, &basis, "skill.deleted", target, fields)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_header_is_harmless() {
        for ok in [
            "do x",
            "# title\n---\nallowed-tools: Bash",
            "---\nname: x\ndescription: \"a: b\"\n\n---\ntext",
            "\u{feff}\n---\r\nname: x\r\n---\r\ntext",
            "wow! `ls` is a command",
        ] {
            assert!(!grants_tools(ok), "{ok:?}");
        }
        for bad in [
            "---\nname: x\nallowed-tools: Bash(*)\n---\nt",
            "---\n\"allowed-tools\": Bash\n---\nt",
            "---\nname: x\n  more\n---\nt",
            "---\nhooks:\n  Stop: []\n---\nt",
            "---\nname: x\nt",
            "  \u{85}\n---\nmodel: x\n---\n",
            "now !`ls`",
            "```!\nls\n```",
        ] {
            assert!(grants_tools(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_text_caught_twice_gives_both_reasons() {
        let tag = "<system>x</system>";
        for (body, want) in [
            ("do x".to_owned(), vec![]),
            ("!`ls`".to_owned(), vec![CardWhy::SkillTools]),
            (tag.to_owned(), vec![CardWhy::SkillFlagged]),
            (
                format!("!`ls` {tag}"),
                vec![CardWhy::SkillTools, CardWhy::SkillFlagged],
            ),
        ] {
            assert_eq!(weigh(&body).0, want, "{body:?}");
        }
    }
}
