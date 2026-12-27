//! 단계 처분 스냅숏(`thread_plan.dispose`)의 순수 함수 — 훑기(`loops::plan_dispose`)가 본 미처분 단계를 계획 행에 적어 두고,
//! 읽기(`core::thread_plan_read`·`core::msg_list`)가 그것을 문서와 대조해 화면에 싣는다. I/O 가 없다.
//!
//! - 모양: `{"at": 초, "steps": {"<단계 id>": {"shape", "state", "since": 초, "wokenAt": 초?, "reviewAt": 초?,
//!   "sig": {"delegation","turn","card","watch","dep"}}}}`(초는 epoch). 계획 문서(`doc`)·`rev`·`updated_at` 과 따로 움직인다.
//! - 쓰기([`tick`]): 단계 집합·꼴·근거가 **바뀌었을 때**, 그리고 미처분이 남아 있는 동안 [`WRITE_SEC`] 마다 한 번(살아 있다는 표시).
//!   `since` 는 그 단계를 처음 미처분으로 본 때이고 미처분인 동안 이어진다. `wokenAt` 은 관리자를 부른 때([`mark_woken`]).
//! - 읽기([`view_json`]·[`view_count`]): [`STALE_SEC`] 안에 적힌 스냅숏만 믿는다(훑기 창 밖으로 밀린 계획의 낡은 표시를 버린다).
//!   문서에서 그 단계가 없거나 끝났거나 판정 때와 상태가 다르면 싣지 않는다 — 새 판정은 다음 훑기가 적는다.
use super::plan_dispose::{Detail, StepSignals};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// 미처분이 남아 있는 동안 스냅숏을 다시 적는 간격(초).
pub const WRITE_SEC: i64 = 600;
/// 이보다 오래된 스냅숏은 읽지 않는다(초).
pub const STALE_SEC: i64 = 3600;
/// 한 계획에 적는 미처분 단계 수 상한.
pub const MAX_STEPS: usize = 200;

/// 스냅숏의 단계 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snap {
    pub shape: String,
    pub state: String,
    pub since: i64,
    pub woken_at: Option<i64>,
    pub review_at: Option<i64>,
    pub signals: StepSignals,
}

/// 계획 한 장의 스냅숏.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// 마지막으로 적은 때.
    pub at: i64,
    pub steps: BTreeMap<String, Snap>,
}

impl Snapshot {
    /// 칸 값 → 스냅숏. 모양이 다른 것은 버린다(빈 스냅숏).
    pub fn parse(v: &Value) -> Self {
        let steps = v["steps"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(id, s)| {
                let sig = &s["sig"];
                let b = |k: &str| sig[k].as_bool().unwrap_or(false);
                Some((
                    id.clone(),
                    Snap {
                        shape: s["shape"].as_str()?.to_string(),
                        state: s["state"].as_str()?.to_string(),
                        since: s["since"].as_i64()?,
                        woken_at: s["wokenAt"].as_i64(),
                        review_at: s["reviewAt"].as_i64(),
                        signals: StepSignals {
                            delegation: b("delegation"),
                            turn: b("turn"),
                            card: b("card"),
                            watch: b("watch"),
                            dep: b("dep"),
                        },
                    },
                ))
            })
            .collect();
        Self {
            at: v["at"].as_i64().unwrap_or(0),
            steps,
        }
    }

    pub fn to_json(&self) -> Value {
        let steps: Map<String, Value> = self
            .steps
            .iter()
            .map(|(id, s)| {
                let mut o = Map::new();
                o.insert("shape".into(), json!(s.shape));
                o.insert("state".into(), json!(s.state));
                o.insert("since".into(), json!(s.since));
                if let Some(t) = s.woken_at {
                    o.insert("wokenAt".into(), json!(t));
                }
                if let Some(t) = s.review_at {
                    o.insert("reviewAt".into(), json!(t));
                }
                o.insert("sig".into(), signals_json(&s.signals));
                (id.clone(), Value::Object(o))
            })
            .collect();
        json!({ "at": self.at, "steps": steps })
    }

    /// 최근에 적혔나 — 읽기가 믿어도 되나.
    pub fn live(&self, now: i64) -> bool {
        now.saturating_sub(self.at) <= STALE_SEC
    }
}

fn signals_json(s: &StepSignals) -> Value {
    json!({ "delegation": s.delegation, "turn": s.turn, "card": s.card, "watch": s.watch, "dep": s.dep })
}

/// 이번 훑기의 미처분 단계(`details`, 문서 순서)로 스냅숏을 잇는다 — (새 스냅숏, 적어야 하나).
/// 낡은 스냅숏은 없던 것으로 본다(`since` 를 새로 잰다). 단계는 [`MAX_STEPS`] 개까지 적는다.
pub fn tick(prev: &Snapshot, now: i64, details: &[Detail]) -> (Snapshot, bool) {
    let live = prev.live(now);
    let steps: BTreeMap<String, Snap> = details
        .iter()
        .take(MAX_STEPS)
        .map(|d| {
            let old = prev.steps.get(&d.id).filter(|_| live);
            (
                d.id.clone(),
                Snap {
                    shape: d.shape.as_str().to_string(),
                    state: d.state.clone(),
                    since: old.map_or(now, |o| o.since),
                    woken_at: old.and_then(|o| o.woken_at),
                    review_at: d.review_at,
                    signals: d.signals,
                },
            )
        })
        .collect();
    let changed = steps != prev.steps;
    let beat = !steps.is_empty() && now.saturating_sub(prev.at) >= WRITE_SEC;
    let dirty = changed || beat;
    (
        Snapshot {
            at: if dirty { now } else { prev.at },
            steps,
        },
        dirty,
    )
}

/// 관리자를 부른 때를 적는다 — 스냅숏에 있는 단계만. 하나라도 적었으면 `true`.
pub fn mark_woken(snap: &mut Snapshot, ids: &[String], now: i64) -> bool {
    let mut any = false;
    for id in ids {
        if let Some(s) = snap.steps.get_mut(id) {
            s.woken_at = Some(now);
            any = true;
        }
    }
    any
}

/// epoch 초 → `toISOString` 꼴.
fn iso(secs: i64) -> Option<String> {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.format("%Y-%m-%dT%H:%M:%S.000Z").to_string())
}

/// 지금 보일 단계들 — 문서 순서. 살아 있는 스냅숏에 있고, 문서에서 끝나지 않았고, 판정 때와 상태가 같은 것만.
fn shown<'a>(
    doc: &'a Value,
    snap: &'a Snapshot,
    now: i64,
) -> impl Iterator<Item = (&'a str, &'a Snap)> {
    // 닫힌 계획(EC8)은 스냅숏이 다음 훑기에 비워지기 전에도 바로 「손볼 곳」이 없다.
    let live = snap.live(now) && !crate::core::plan_dispose::plan_closed(doc);
    doc["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(move |_| live)
        .filter_map(move |s| {
            let id = s["id"].as_str()?;
            let state = s["state"].as_str()?;
            let found = snap.steps.get(id)?;
            (state != "done" && state == found.state).then_some((id, found))
        })
}

/// 보일 미처분 단계 수 — 목록 행의 `planProgress.undisposed`.
pub fn view_count(doc: &Value, snap: &Snapshot, now: i64) -> usize {
    shown(doc, snap, now).count()
}

/// 계획 읽기 답의 `undisposed` — `{ "<id>": { "shape", "since", "wokenAt"|null, "reviewAt"?, "signals": {…} } }`. 없으면 `None`.
pub fn view_json(doc: &Value, snap: &Snapshot, now: i64) -> Option<String> {
    // 문서 순서를 지키려고 바깥 객체는 손으로 잇는다(`serde_json::Map` 은 키 순서를 보장하지 않는다).
    let parts: Vec<String> = shown(doc, snap, now)
        .filter_map(|(id, s)| {
            let mut o = Map::new();
            o.insert("shape".into(), json!(s.shape));
            o.insert("since".into(), json!(iso(s.since)?));
            o.insert("wokenAt".into(), json!(s.woken_at.and_then(iso)));
            if let Some(t) = s.review_at.and_then(iso) {
                o.insert("reviewAt".into(), json!(t));
            }
            o.insert("signals".into(), signals_json(&s.signals));
            Some(format!("{}:{}", json!(id), Value::Object(o)))
        })
        .collect();
    (!parts.is_empty()).then(|| format!("{{{}}}", parts.join(",")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plan_dispose::Shape;

    fn detail(id: &str, shape: Shape, state: &str) -> Detail {
        Detail {
            id: id.into(),
            shape,
            state: state.into(),
            signals: StepSignals::default(),
            review_at: None,
        }
    }

    #[test]
    fn tick_writes_on_change_and_on_the_heartbeat_only() {
        let now = 1_000_000;
        let one = [detail("s1", Shape::Idle, "active")];
        // 미처분이 없던 계획은 적지 않는다.
        let (empty, dirty) = tick(&Snapshot::default(), now, &[]);
        assert!(!dirty && empty.steps.is_empty());
        // 처음 보면 적는다 — since 는 지금.
        let (a, dirty) = tick(&Snapshot::default(), now, &one);
        assert!(dirty);
        assert_eq!((a.at, a.steps["s1"].since), (now, now));
        // 같은 것은 심박 전에는 안 적는다.
        let (b, dirty) = tick(&a, now + WRITE_SEC - 1, &one);
        assert!(!dirty);
        assert_eq!(b.at, now);
        // 심박 — since 는 이어진다.
        let (c, dirty) = tick(&a, now + WRITE_SEC, &one);
        assert!(dirty);
        assert_eq!((c.at, c.steps["s1"].since), (now + WRITE_SEC, now));
        // 꼴이 바뀌면 적고, since·wokenAt 은 이어진다.
        let mut woke = a.clone();
        assert!(mark_woken(&mut woke, &["s1".into(), "s9".into()], now + 5));
        let (d, dirty) = tick(
            &woke,
            now + 10,
            &[detail("s1", Shape::ReviewDue, "blocked")],
        );
        assert!(dirty);
        let s = &d.steps["s1"];
        assert_eq!(
            (s.shape.as_str(), s.since, s.woken_at),
            ("review_due", now, Some(now + 5))
        );
        // 다 풀리면 빈 스냅숏을 한 번 적는다.
        let (e, dirty) = tick(&d, now + 20, &[]);
        assert!(dirty && e.steps.is_empty());
        assert!(!tick(&e, now + 20 + WRITE_SEC, &[]).1);
        // 낡은 스냅숏은 잇지 않는다.
        let (f, _) = tick(&a, now + STALE_SEC + 1, &one);
        assert_eq!(f.steps["s1"].since, now + STALE_SEC + 1);
    }

    #[test]
    fn json_round_trips_and_drops_malformed_steps() {
        let now = 1_000_000;
        let mut d = detail("s1", Shape::ReviewDue, "blocked");
        d.review_at = Some(now - 60);
        d.signals.turn = true;
        let (mut snap, _) = tick(&Snapshot::default(), now, &[d]);
        mark_woken(&mut snap, &["s1".into()], now + 1);
        assert_eq!(Snapshot::parse(&snap.to_json()), snap);
        let bad = json!({ "at": now, "steps": { "s1": { "shape": "idle" }, "s2": 3 } });
        assert!(Snapshot::parse(&bad).steps.is_empty());
        assert_eq!(Snapshot::parse(&json!({})), Snapshot::default());
        assert_eq!(Snapshot::parse(&Value::Null), Snapshot::default());
    }

    #[test]
    fn view_checks_the_document_and_the_snapshot_age() {
        let now = 1_700_000_000;
        let mut due = detail("s2", Shape::ReviewDue, "blocked");
        due.review_at = Some(now - 3600);
        let (mut snap, _) = tick(
            &Snapshot::default(),
            now,
            &[
                detail("s1", Shape::Idle, "active"),
                due,
                detail("s3", Shape::Startable, "pending"),
                detail("s4", Shape::Idle, "active"),
            ],
        );
        mark_woken(&mut snap, &["s1".into()], now + 60);
        // s3 은 그 사이 시작됐고(상태가 다름) s4 는 끝났다. s5 는 스냅숏에 없다.
        let doc = json!({ "steps": [
            { "id": "s2", "state": "blocked" },
            { "id": "s1", "state": "active" },
            { "id": "s3", "state": "active" },
            { "id": "s4", "state": "done" },
            { "id": "s5", "state": "active" },
        ] });
        assert_eq!(view_count(&doc, &snap, now + 120), 2);
        let text = view_json(&doc, &snap, now + 120).unwrap();
        // 문서 순서로 싣는다.
        assert!(text.find("\"s2\"").unwrap() < text.find("\"s1\"").unwrap());
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v.as_object().unwrap().len(), 2);
        assert_eq!(v["s1"]["shape"], "idle");
        assert_eq!(v["s1"]["since"], "2023-11-14T22:13:20.000Z");
        assert_eq!(v["s1"]["wokenAt"], "2023-11-14T22:14:20.000Z");
        assert!(v["s1"].get("reviewAt").is_none());
        assert_eq!(v["s1"]["signals"]["turn"], false);
        assert_eq!(v["s2"]["wokenAt"], Value::Null);
        assert_eq!(v["s2"]["reviewAt"], "2023-11-14T21:13:20.000Z");
        // 낡았으면 아무것도 안 보인다.
        assert_eq!(view_json(&doc, &snap, now + STALE_SEC + 1), None);
        assert_eq!(view_count(&doc, &snap, now + STALE_SEC + 1), 0);
        assert_eq!(view_json(&json!({ "steps": [] }), &snap, now), None);
        assert_eq!(view_json(&doc, &Snapshot::default(), now), None);
    }
}
