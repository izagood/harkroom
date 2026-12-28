//! 「쓰는 차례」의 줄에서 **에이전트가 돌 기기**를 셈해, 지금 문지기가 받는 기기와 견줘 적기만 한다(그림자 — 도는 기기는 그대로다).
//!
//! 지금은 배정(`agent_assignment`)과 더한 기기(`agent_operator_allow`)가 도는 기기를 정한다. 새 계산은 저장된 목록 없이 줄에서 셈한다.
//!
//! | 줄 | 새 계산에서 돌 기기 |
//! |---|---|
//! | 구독 풀 | 그 풀이 있는(`credential_presence`) 기기 전부 |
//! | 이름이 `default` 인 codex 풀 | 한 기기에만 묶는다 — 로그인만 해도 생기는 이름이라 기기마다 다른 계정일 수 있다. 지금은 [옛 줄](#옛-줄) 조건 |
//! | 기기 로그인 | 줄에 적힌 기기 |
//! | 기기가 안 적힌 옛 로그인 줄 | [옛 줄](#옛-줄) 조건 |
//! | 자격을 한 번도 설정하지 않은 에이전트 | 지금은 도는 기기의 로그인으로 돈다 — 기기가 안 적힌 옛 로그인 줄과 같다 |
//! | API 키 | 줄에 적은 기기(`agent_exec_credential_device`). 적은 것이 없거나 적힌 기기가 모두 폐기됐으면 모름(기기를 다시 등록하면 옛 id 만 남는다) |
//!
//! 모든 줄에 같은 조건이 붙는다: 에이전트 주인 = 기기 주인 = 줄을 넣은 사람(풀·기기 로그인은 = 자격 주인), 기기는 폐기되지 않음.
//! 지금 판정은 키 줄과 옛 로그인 줄을 넣은 사람을 보지 않는다 — 주인이 넣지 않은 그 줄 때문에 멈추는 짝은 `would_stop_not_owner` 로 따로 센다.
//! 기기가 꺼져 있는 것은 보지 않는다 — 꺼져도 자리는 남는다. 로그인이 모두 풀린 기기(`usable` = 0)는 쉰다.
//!
//! # 옛 줄
//! 지금 배정된 기기이고 그 에이전트가 거기서 턴을 돈 기록(`secret_turn_lease`)이 있을 때만 그 기기로 본다. 아니면 모름이다.
//!
//! - **쓰지 않는다.** 읽기 한 번([`PAIRS_SQL`])과 측정 줄([`KIND`])·로그 한 줄뿐이다. 어느 판정도 이 결과를 읽지 않는다.
//! - 갈린 (에이전트, 기기)만 적고, 앞에 적은 것과 같으면 다시 적지 않는다(프로세스 안 기억 — 재기동하면 한 번 더 적힌다).
//! - 모름인 줄이 있는 에이전트의 「지금만 도는 기기」는 멈춘다고 세지 않고 `unknown` 이다.
//! - 아직 못 보는 것: 기기에서 지운 풀([`super::pool_shadow`] 이 따로 센다), 기기에서 사람이 한 「빼기」(서버가 모른다).
use serde_json::json;
use sqlx::PgPool;
use std::collections::HashMap;
use std::time::Duration;

/// 측정 종류 — `account_id` 는 에이전트, `ref_id` 는 기기, `detail.branch` 는 판정([`Verdict::as_str`]).
pub const KIND: &str = "device.run_shadow";

/// 기동 뒤 첫 셈까지와 그 뒤의 간격.
const FIRST_AFTER: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_secs(600);
/// 한 번에 적는 측정 줄 수 — 넘는 것은 다음 셈에서 적는다.
const MAX_NOTES: usize = 200;

/// 이 셈이 읽는 것(쓰기 없음 — 측정 줄은 `measure` 가 자기 권한으로 쓴다).
pub const RUN_SHADOW_PRIVILEGES: &[(&str, &str)] = &[
    ("account", "SELECT"),
    ("agent_config", "SELECT"),
    ("agent_assignment", "SELECT"),
    ("agent_operator_allow", "SELECT"),
    ("agent_exec_credential", "SELECT"),
    ("agent_exec_credential_device", "SELECT"),
    ("agent_exec_credential_set", "SELECT"),
    ("exec_credential", "SELECT"),
    ("credential_presence", "SELECT"),
    ("operator.id", "SELECT"),
    ("operator.owner_account_id", "SELECT"),
    ("operator.revoked_at", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.operator_id", "SELECT"),
];

/// (에이전트, 기기)마다 한 줄 — 지금 받거나(`now_runs`) 새 계산의 근거가 있는(`runs`·`rests`) 짝만.
/// `$1` = 문지기가 더한 기기도 받나(`gate_shadow::gate_on`) · `$2` = 에이전트 하나로 좁히기(null 이면 전부).
/// `undecided` 는 그 에이전트에 기기를 정할 수 없는 줄이 있나 · `skipped` 는 주인이 넣지 않은(넣은 이가 빈 것 포함) 키·옛 로그인 줄이 있나.
/// 미설정 에이전트의 줄은 자격 id 가 없다(null) — 그래서 `basis` 와 `is not distinct from` 으로 잇는다.
pub const PAIRS_SQL: &str = "with ag as ( \
       select a.id, g.owner_account_id as owner, coalesce(g.credential_scope, 'none') as scope, \
              exists (select 1 from agent_exec_credential_set z where z.agent_id = a.id) as configured \
         from account a left join agent_config g on g.account_id = a.id \
        where a.kind = 'agent' and a.deleted_at is null and a.disabled_at is null \
          and ($2::uuid is null or a.id = $2::uuid) \
     ), line as ( \
       select ag.id as agent_id, ag.owner, c.id as cred_id, c.operator_id as cred_device, \
              case when c.kind = 'key' then 'key' \
                   when c.kind = 'pool' and c.pool_harness = 'codex' and c.pool_name = 'default' then 'old' \
                   when c.kind = 'pool' then 'pool' \
                   when c.operator_id is null then 'old' \
                   else 'login' end as how, \
              c.kind = 'pool' as is_pool \
         from ag \
         join agent_exec_credential x on x.agent_id = ag.id and x.added_by = ag.owner \
         join exec_credential c on c.id = x.credential_id \
        where c.kind = 'key' or (c.kind = 'local' and c.operator_id is null) or c.owner_account_id = ag.owner \
       union all \
       select ag.id, ag.owner, null::uuid, null::uuid, 'old', false from ag where not ag.configured \
     ), skipped as ( \
       select distinct ag.id as agent_id from ag \
         join agent_exec_credential x on x.agent_id = ag.id and x.added_by is distinct from ag.owner \
         join exec_credential c on c.id = x.credential_id \
        where c.kind = 'key' or (c.kind = 'local' and c.operator_id is null) \
     ), basis as ( \
       select l.agent_id, l.cred_id, p.operator_id, coalesce(p.usable, 1) > 0 as awake \
         from line l join credential_presence p on p.credential_id = l.cred_id \
         join operator o on o.id = p.operator_id and o.revoked_at is null and o.owner_account_id = l.owner \
        where l.how = 'pool' \
       union all \
       select l.agent_id, l.cred_id, o.id, \
              coalesce((select p.usable from credential_presence p \
                         where p.credential_id = l.cred_id and p.operator_id = o.id), 1) > 0 \
         from line l join operator o on o.id = l.cred_device and o.revoked_at is null and o.owner_account_id = l.owner \
        where l.how = 'login' \
       union all \
       select l.agent_id, l.cred_id, o.id, true \
         from line l join agent_exec_credential_device d on d.agent_id = l.agent_id and d.credential_id = l.cred_id \
         join operator o on o.id = d.operator_id and o.revoked_at is null and o.owner_account_id = l.owner \
        where l.how = 'key' \
       union all \
       select l.agent_id, l.cred_id, o.id, coalesce(p.usable, 1) > 0 \
         from line l join agent_assignment s on s.agent_id = l.agent_id \
         join operator o on o.id = s.operator_id and o.revoked_at is null and o.owner_account_id = l.owner \
         left join credential_presence p on p.credential_id = l.cred_id and p.operator_id = o.id \
        where l.how = 'old' and (not l.is_pool or p.credential_id is not null) \
          and exists (select 1 from secret_turn_lease t where t.agent_id = l.agent_id and t.operator_id = o.id) \
     ), undecided as ( \
       select distinct l.agent_id from line l \
        where (l.how = 'old' and not exists (select 1 from basis b where b.agent_id = l.agent_id and b.cred_id is not distinct from l.cred_id)) \
           or (l.how = 'key' and not exists (select 1 from agent_exec_credential_device d \
                                               join operator o on o.id = d.operator_id and o.revoked_at is null \
                                              where d.agent_id = l.agent_id and d.credential_id = l.cred_id)) \
     ), now_on as ( \
       select s.agent_id, s.operator_id from agent_assignment s \
         join ag on ag.id = s.agent_id join operator o on o.id = s.operator_id and o.revoked_at is null \
       union \
       select w.agent_id, w.operator_id from agent_operator_allow w \
         join ag on ag.id = w.agent_id join operator o on o.id = w.operator_id and o.revoked_at is null \
        where $1::boolean and (ag.scope <> 'personal' or ag.owner = o.owner_account_id) \
          and exists (select 1 from agent_assignment s where s.agent_id = w.agent_id) \
     ), pair as ( \
       select agent_id, operator_id from now_on union select agent_id, operator_id from basis \
     ) \
     select pair.agent_id::text, pair.operator_id::text, \
            exists (select 1 from now_on n where n.agent_id = pair.agent_id and n.operator_id = pair.operator_id), \
            exists (select 1 from basis b where b.agent_id = pair.agent_id and b.operator_id = pair.operator_id and b.awake), \
            exists (select 1 from basis b where b.agent_id = pair.agent_id and b.operator_id = pair.operator_id and not b.awake), \
            exists (select 1 from undecided u where u.agent_id = pair.agent_id), \
            exists (select 1 from skipped k where k.agent_id = pair.agent_id), \
            o.owner_account_id is distinct from ag.owner \
       from pair join ag on ag.id = pair.agent_id join operator o on o.id = pair.operator_id \
      order by 1, 2";

/// 짝 하나를 읽은 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    pub agent: String,
    pub device: String,
    /// 지금 문지기가 받는다.
    pub now_runs: bool,
    /// 새 계산의 근거가 있고 로그인도 살아 있다.
    pub runs: bool,
    /// 근거는 있는데 로그인이 모두 풀린 줄이 있다.
    pub rests: bool,
    /// 그 에이전트에 기기를 정할 수 없는 줄이 있다.
    pub undecided: bool,
    /// 주인이 넣지 않은 키·옛 로그인 줄이 있다 — 새 계산은 세지 않는다.
    pub skipped: bool,
    /// 기기 주인이 에이전트 주인이 아니다.
    pub foreign: bool,
}

/// 새 계산으로 켜면 그 짝이 어떻게 되나.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Verdict {
    /// 지금도 돌고 그대로 돈다.
    Same,
    /// 새로 돈다.
    WouldRun,
    /// 남의 기기라 멈춘다 — 줄을 더 알아도 바뀌지 않는다.
    WouldStopForeign,
    /// 로그인이 모두 풀려 쉰다(다시 로그인하면 돌아온다).
    WouldRest,
    /// 주인이 넣지 않은 키·옛 로그인 줄이 있고 다른 근거가 없어 멈춘다 — 지금은 그 줄로 돌 수 있다.
    WouldStopNotOwner,
    /// 근거가 없어 멈춘다.
    WouldStop,
    /// 기기를 정할 수 없는 줄이 있어 모른다.
    Unknown,
    /// 지금도 안 돌고 새 계산에서도 쉰다 — 바뀌는 것이 없다.
    StaysOff,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Same => "same",
            Self::WouldRun => "would_run",
            Self::WouldStopForeign => "would_stop_foreign",
            Self::WouldRest => "would_rest",
            Self::WouldStopNotOwner => "would_stop_not_owner",
            Self::WouldStop => "would_stop",
            Self::Unknown => "unknown",
            Self::StaysOff => "stays_off",
        }
    }

    /// 새 계산으로 켰을 때 달라지거나 모르는 짝인가.
    pub fn differs(self) -> bool {
        !matches!(self, Self::Same | Self::StaysOff)
    }
}

/// 짝 하나의 판정(순수).
pub fn verdict(p: &Pair) -> Verdict {
    match (p.now_runs, p.runs) {
        (true, true) => Verdict::Same,
        (false, true) => Verdict::WouldRun,
        (false, false) => Verdict::StaysOff,
        (true, false) if p.foreign => Verdict::WouldStopForeign,
        (true, false) if p.undecided => Verdict::Unknown,
        (true, false) if p.rests => Verdict::WouldRest,
        (true, false) if p.skipped => Verdict::WouldStopNotOwner,
        (true, false) => Verdict::WouldStop,
    }
}

/// 짝을 읽는다. 쓰지 않는다.
pub async fn pairs(
    pool: &PgPool,
    allow_counts: bool,
    agent: Option<&str>,
) -> Result<Vec<Pair>, sqlx::Error> {
    type Row = (String, String, bool, bool, bool, bool, bool, bool);
    let rows: Vec<Row> = sqlx::query_as(PAIRS_SQL)
        .bind(allow_counts)
        .bind(agent)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(
            |(agent, device, now_runs, runs, rests, undecided, skipped, foreign)| Pair {
                agent,
                device,
                now_runs,
                runs,
                rests,
                undecided,
                skipped,
                foreign,
            },
        )
        .collect())
}

/// 앞에 적은 판정. 달라진 짝만 새로 적는다.
#[derive(Default)]
struct Noted(HashMap<(String, String), Verdict>);

impl Noted {
    /// 이번에 적을 짝 — 판정이 바뀐 것만, [`MAX_NOTES`] 까지. 사라진 짝은 잊는다. 갈렸다가 같아진 것도 한 번 적는다.
    fn changed<'a>(&mut self, now: &'a [Pair]) -> Vec<(&'a Pair, Verdict)> {
        let current: HashMap<(&str, &str), Verdict> = now
            .iter()
            .map(|p| ((p.agent.as_str(), p.device.as_str()), verdict(p)))
            .collect();
        self.0
            .retain(|(a, d), _| current.contains_key(&(a.as_str(), d.as_str())));
        let mut out = vec![];
        for p in now {
            if out.len() >= MAX_NOTES {
                break;
            }
            let v = verdict(p);
            let key = (p.agent.clone(), p.device.clone());
            let same = match self.0.get(&key) {
                Some(prev) => *prev == v,
                None => !v.differs(),
            };
            if !same {
                self.0.insert(key, v);
                out.push((p, v));
            }
        }
        out
    }
}

/// 측정 줄 하나(순수).
pub fn event(p: &Pair, v: Verdict) -> super::measure::Event {
    super::measure::Event {
        kind: KIND,
        account_id: Some(p.agent.clone()),
        ref_id: Some(p.device.clone()),
        detail: Some(json!({
            "branch": v.as_str(),
            "undecided": p.undecided,
            "skipped": p.skipped,
        })),
        ..Default::default()
    }
}

/// 로그 한 줄 — 수만 적는다(순수).
pub fn summary(pairs: &[Pair]) -> String {
    let n = |want: Verdict| pairs.iter().filter(|p| verdict(p) == want).count();
    [
        Verdict::Same,
        Verdict::WouldRun,
        Verdict::WouldStop,
        Verdict::WouldStopNotOwner,
        Verdict::WouldStopForeign,
        Verdict::WouldRest,
        Verdict::Unknown,
    ]
    .map(|v| format!("{}={}", v.as_str(), n(v)))
    .join(" ")
}

/// 일꾼을 띄운다. 읽기 권한이 없으면 이 기록만 끈다. `gate_shadow::enable` 뒤에 부른다.
pub async fn spawn(db: PgPool) {
    match crate::write::missing_in(&db, RUN_SHADOW_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {}
        Ok(m) => {
            eprintln!("run device shadow: off (missing {})", m.join(", "));
            return;
        }
        Err(e) => {
            eprintln!(
                "run device shadow: off (privilege check failed: {})",
                crate::db_trace::kind(&e)
            );
            return;
        }
    }
    tokio::spawn(async move {
        let mut noted = Noted::default();
        let mut last = String::new();
        tokio::time::sleep(FIRST_AFTER).await;
        loop {
            match pairs(&db, super::gate_shadow::gate_on(), None).await {
                Ok(rows) => {
                    for (p, v) in noted.changed(&rows) {
                        super::measure::record(event(p, v));
                    }
                    let line = summary(&rows);
                    if line != last {
                        eprintln!("run device shadow: {line}");
                        last = line;
                    }
                }
                Err(e) => eprintln!("run device shadow: skipped ({})", crate::db_trace::kind(&e)),
            }
            tokio::time::sleep(EVERY).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(device: &str, now_runs: bool, runs: bool) -> Pair {
        Pair {
            agent: "a".into(),
            device: device.into(),
            now_runs,
            runs,
            rests: false,
            undecided: false,
            skipped: false,
            foreign: false,
        }
    }

    #[test]
    fn an_undecided_line_never_reads_as_a_stop() {
        let stop = pair("d", true, false);
        assert_eq!(verdict(&stop), Verdict::WouldStop);
        let undecided = Pair {
            undecided: true,
            rests: true,
            ..stop.clone()
        };
        assert_eq!(verdict(&undecided), Verdict::Unknown);
        // 남의 기기는 어느 줄로도 돌 수 없다 — 모름이 아니다.
        let foreign = Pair {
            foreign: true,
            ..undecided
        };
        assert_eq!(verdict(&foreign), Verdict::WouldStopForeign);
        let rest = Pair {
            rests: true,
            skipped: true,
            ..stop.clone()
        };
        assert_eq!(verdict(&rest), Verdict::WouldRest);
        let skipped = Pair {
            skipped: true,
            ..stop
        };
        assert_eq!(verdict(&skipped), Verdict::WouldStopNotOwner);
    }

    #[test]
    fn a_note_keeps_the_reasons_its_branch_hides() {
        let p = Pair {
            undecided: true,
            skipped: true,
            ..pair("d", true, false)
        };
        assert_eq!(
            event(&p, verdict(&p)).detail,
            Some(json!({ "branch": "unknown", "undecided": true, "skipped": true }))
        );
    }

    #[test]
    fn a_live_basis_wins_over_a_resting_one() {
        for (now_runs, want) in [(true, Verdict::Same), (false, Verdict::WouldRun)] {
            let p = Pair {
                rests: true,
                undecided: true,
                ..pair("d", now_runs, true)
            };
            assert_eq!(verdict(&p), want);
        }
    }

    #[test]
    fn only_changes_are_noted() {
        let mut noted = Noted::default();
        let same = [pair("d", true, true)];
        let split = [pair("d", true, false)];
        assert!(noted.changed(&same).is_empty());
        assert_eq!(noted.changed(&split).len(), 1);
        assert!(noted.changed(&split).is_empty());
        assert_eq!(noted.changed(&same)[0].1, Verdict::Same);
        assert!(noted.changed(&same).is_empty());
        // 사라졌다가 다시 갈리면 다시 적는다.
        assert_eq!(noted.changed(&split).len(), 1);
        assert!(noted.changed(&[]).is_empty());
        assert_eq!(noted.changed(&split).len(), 1);
    }

    #[test]
    fn notes_over_the_cap_wait_for_the_next_pass() {
        let mut noted = Noted::default();
        let many: Vec<Pair> = (0..MAX_NOTES + 3)
            .map(|i| pair(&format!("d{i}"), true, false))
            .collect();
        assert_eq!(noted.changed(&many).len(), MAX_NOTES);
        assert_eq!(noted.changed(&many).len(), 3);
        assert!(noted.changed(&many).is_empty());
    }

    #[test]
    fn the_log_line_has_counts_only() {
        let rows = [pair("dev-1", true, true), pair("dev-2", false, true)];
        let s = summary(&rows);
        assert!(s.starts_with("same=1 would_run=1 would_stop=0"), "{s}");
        assert!(!s.contains("dev-"));
    }
}
