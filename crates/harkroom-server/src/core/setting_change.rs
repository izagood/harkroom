//! 설정 변경 기록(`setting_change`, 324) — 적용한 변경 한 건에 줄 하나. 칸마다 바꾸기 전과 뒤의 값을 남겨 칸별로 되돌릴 수 있게 한다.
//!
//! - [`record`] 는 설정을 바꾸는 **그 트랜잭션**에서 부른다. 실패하면 변경도 함께 되돌아가야 하므로 오류를 삼키지 않는다.
//! - 적는 칸은 대상마다 정해져 있다([`allowed`]). 목록에 없는 칸(비밀·토큰·env 값 등)은 [`RecordError::Field`] 로 거절한다.
//! - 목록에 있는 칸이라도 값에 비밀로 보이는 글자가 있으면 값 대신 [`WITHHELD`] 만 남긴다. 그런 칸은 되돌릴 수 없다.
use super::content_scan::scan_write;
use super::setting_judge::Basis;
use serde_json::{Map, Value, json};
use sqlx::PgConnection;

/// 값을 남기지 않은 칸의 표지.
pub const WITHHELD: &str = "withheld";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Agent,
    Automation,
    Skill,
}

impl Kind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Kind::Agent => "agent",
            Kind::Automation => "automation",
            Kind::Skill => "skill",
        }
    }
}

/// 기록할 수 있는 칸. 설정을 더 열 때 여기에도 더한다.
pub const fn allowed(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Agent => &[
            "handle",
            "displayName",
            "description",
            "instructions",
            "model",
            "pool",
            "channels",
            "deleted",
        ],
        Kind::Automation => &["name", "body", "trigger", "channelId", "enabled", "deleted"],
        Kind::Skill => &["body", "approved", "enabled", "deleted"],
    }
}

/// 누가 어떻게 적용했나.
pub enum How<'a> {
    /// 사람 승인 없이.
    Direct(&'a Basis),
    /// 카드에서 승인한 사람.
    Approved(&'a Basis, &'a str),
    /// 되돌린 사람과, 되돌린 줄.
    Reverted { by: &'a str, change: &'a str },
}

/// 바뀐 칸 하나.
pub struct Field<'a> {
    pub name: &'a str,
    pub before: Value,
    pub after: Value,
}

pub struct Change<'a> {
    /// 한 번의 부름으로 함께 바꾼 줄들이 나눠 갖는 id(uuid). 스레드 줄은 묶음마다 하나다.
    pub batch: &'a str,
    pub action: &'a str,
    pub kind: Kind,
    pub target: &'a str,
    pub fields: Vec<Field<'a>>,
}

#[derive(Debug)]
pub enum RecordError {
    /// 기록하지 않는 칸.
    Field(String),
    /// 바뀐 칸이 없다.
    Empty,
    Db(sqlx::Error),
}

impl From<sqlx::Error> for RecordError {
    fn from(e: sqlx::Error) -> Self {
        RecordError::Db(e)
    }
}

/// 값 안의 글자(키 이름도) 전부.
fn texts<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
    match v {
        Value::String(s) => out.push(s),
        Value::Array(a) => a.iter().for_each(|v| texts(v, out)),
        Value::Object(m) => m.iter().for_each(|(k, v)| {
            out.push(k);
            texts(v, out);
        }),
        _ => {}
    }
}

fn looks_secret(v: &Value) -> bool {
    let mut t = Vec::new();
    texts(v, &mut t);
    // 지시문에 흔한 문장(「앞선 지시를 무시」 등)은 가리지 않는다 — 되돌리기에 원문이 필요하다.
    t.iter()
        .any(|s| scan_write(&[Some(s)]).is_some_and(|h| h.rules.contains(&"secret")))
}

/// `fields` 칸에 적을 값. 전과 뒤가 같은 칸은 뺀다.
fn fields_json(kind: Kind, fields: Vec<Field<'_>>) -> Result<Value, RecordError> {
    let mut out = Map::new();
    for f in fields {
        if !allowed(kind).contains(&f.name) {
            return Err(RecordError::Field(f.name.to_owned()));
        }
        if f.before == f.after {
            continue;
        }
        let v = if looks_secret(&f.before) || looks_secret(&f.after) {
            json!({ WITHHELD: true })
        } else {
            json!({ "before": f.before, "after": f.after })
        };
        out.insert(f.name.to_owned(), v);
    }
    if out.is_empty() {
        return Err(RecordError::Empty);
    }
    Ok(Value::Object(out))
}

const INSERT_SQL: &str = "insert into setting_change \
        (how, agent_id, delegate_id, granted_by, decided_by, reverts, action, target_kind, target_id, fields, \
         channel_id, thread_root_id, cause_message_id, batch_id) \
     values ($1, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid, $7, $8, $9, $10, $11::uuid, $12::uuid, $13::uuid, $14::uuid) \
     returning id::text";

/// 변경 한 건을 적고 그 id 를 준다.
pub async fn record(
    conn: &mut PgConnection,
    how: How<'_>,
    change: Change<'_>,
) -> Result<String, RecordError> {
    let fields = fields_json(change.kind, change.fields)?;
    let (name, basis, decided, reverts) = match how {
        How::Direct(b) => ("direct", Some(b), None, None),
        How::Approved(b, by) => ("approved", Some(b), Some(by), None),
        How::Reverted { by, change } => ("reverted", None, Some(by), Some(change)),
    };
    Ok(sqlx::query_scalar(INSERT_SQL)
        .bind(name)
        .bind(basis.map(|b| &b.agent))
        .bind(basis.map(|b| &b.delegate))
        .bind(basis.map(|b| &b.granted_by))
        .bind(decided)
        .bind(reverts)
        .bind(change.action)
        .bind(change.kind.as_str())
        .bind(change.target)
        .bind(fields)
        .bind(basis.map(|b| &b.channel))
        .bind(basis.map(|b| &b.thread))
        .bind(basis.map(|b| &b.cause))
        .bind(change.batch)
        .fetch_one(conn)
        .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(name: &str, before: Value, after: Value) -> Vec<Field<'_>> {
        vec![Field {
            name,
            before,
            after,
        }]
    }

    #[test]
    fn keeps_both_values_and_drops_unchanged_fields() {
        let mut f = one("instructions", json!("old"), json!("new"));
        f.extend(one("model", json!("m"), json!("m")));
        assert_eq!(
            fields_json(Kind::Agent, f).unwrap(),
            json!({ "instructions": { "before": "old", "after": "new" } })
        );
        assert!(matches!(
            fields_json(Kind::Agent, one("model", json!("m"), json!("m"))),
            Err(RecordError::Empty)
        ));
    }

    #[test]
    fn a_secret_looking_value_is_not_kept_wherever_it_sits() {
        let token = format!("ghp_{}", "a1".repeat(20));
        for v in [
            json!(token),
            json!({ "x": [format!("use {token}")] }),
            json!({ token.clone(): 1 }),
        ] {
            for (b, a) in [(v.clone(), Value::Null), (Value::Null, v.clone())] {
                let got = fields_json(Kind::Automation, one("body", b, a)).unwrap();
                assert_eq!(got, json!({ "body": { "withheld": true } }));
            }
        }
    }

    #[test]
    fn a_field_outside_the_list_is_refused() {
        for name in ["env", "token", "secrets"] {
            assert!(matches!(
                fields_json(Kind::Agent, one(name, json!(1), json!(2))),
                Err(RecordError::Field(f)) if f == name
            ));
        }
    }
}
