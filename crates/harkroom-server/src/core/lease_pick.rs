//! X3a — 임대 발급 때 자격을 한 번 골라 같은 tx 에서 임대에 적는다(D10). 턴 답·한도 알림은 그 값을 읽기만 한다.
//!
//! 고르기는 단계 고르기([`super::cred_tier`], `on`)이고, 그것이 답하지 않으면(꺼짐·빈 목록·어느 단계도 못 씀) 정한 줄
//! 하나([`super::agent_exec_credential`] — 스레드 고정 → 에이전트 기본 → 로컬)다. 정한 줄이 한도면 그 턴이 한도에 닿아
//! 한도 대기 길이 받는다.

/// 발급 때 고르기가 더 쓰는 권한 — 임대의 자격 칸을 읽고 적는다(마이그레이션 217). 고르기 자체의 권한은
/// [`super::agent_exec_credential::AGENT_EXEC_CREDENTIAL_PRIVILEGES`] 가 이미 본다.
pub const LEASE_PICK_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease.credential_id", "SELECT"),
    ("secret_turn_lease.credential_id", "UPDATE"),
];

static LEASE_PICK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 발급 때 고르기를 켠다(프로세스에 한 번) — `main.rs` 가 자격 고르기를 켜고 [`LEASE_PICK_PRIVILEGES`] 를 본 뒤 부른다.
/// 단계 고르기 스위치와 따로다(꺼짐·그림자에서도 발급 때 고른다).
pub fn enable_lease_pick() {
    LEASE_PICK.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// 발급 때 고르기가 켜졌나.
pub fn lease_pick_enabled() -> bool {
    LEASE_PICK.load(std::sync::atomic::Ordering::Relaxed)
}

/// 방금 넣은 임대(아직 커밋 전).
pub struct Turn<'a> {
    pub lease_id: &'a str,
    pub agent_id: &'a str,
    pub operator_id: &'a str,
    pub channel_id: &'a str,
    pub thread_root_id: &'a str,
}

/// 발급 때 고른 결과. 커밋 뒤 [`after_commit`] 에 넘긴다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeasePick {
    /// 임대에 적었다(줄 id). `harness` 는 하네스 집합 고르기(X5b, `on` ∧ 권한)가
    /// 고른 하네스다 — 임대 `harness` 칸에 적었고 임대 답에 싣는다. 그 밖에는 `None`(답 모양 그대로).
    Noted {
        id: String,
        harness: Option<String>,
        /// P2(s47) — 단계 고르기(`on`)가 고른 턴의 스레드 줄(선호 빗나감 ↪·돌아옴 ↩·단계 넘어감 ⤵·돌아옴 ⤴).
        /// 바뀔 때만 있다(D6·D9).
        route: Option<super::cred_route::Route>,
    },
    /// 적을 줄이 없다 — 셈 길과 그 갈래.
    Gap {
        cause: super::measure::LeaseGap,
        sub: &'static str,
    },
    /// 단계 고르기(`on`)가 기다림을 냈다 — 부르는 쪽(발급)이 임대를 내지 않는다(security C2).
    Wait { t_star: i16 },
}

/// X5b — 고른 하네스를 임대에 적는다(migration 245).
pub const RECORD_LEASE_HARNESS_SQL: &str =
    "update secret_turn_lease set harness = $2 where id = $1::uuid";

/// 임대 답에 실을 하네스(순수) — 하네스 집합 고르기가 고른 것만.
pub fn lease_harness(pick: Option<&LeasePick>) -> Option<&str> {
    match pick {
        Some(LeasePick::Noted {
            harness: Some(h), ..
        }) => Some(h.as_str()),
        _ => None,
    }
}

/// 기다림이면 그 `T*`(순수) — 발급이 임대를 되돌릴지 정한다.
pub fn tier_wait(pick: &LeasePick) -> Option<i16> {
    match pick {
        LeasePick::Wait { t_star } => Some(*t_star),
        _ => None,
    }
}

/// 임대 발급 tx 안에서 그 턴의 자격 줄을 **한 번** 고르고 임대에 적는다 — 고르기·고정·적기가 한 tx 다(D10).
///
/// - 오퍼레이터가 바라는 자격은 받지 않는다 — 서버가 임대의 스레드·채널로만 고른다.
/// - 키 줄도 적는다(값은 아직 안 연다). 턴 답이 이 값을 읽고 그 줄로 값 사슬을 지난다.
/// - 고르기가 DB 오류로 실패해도 임대는 나가야 한다 — 저장점(savepoint) 안에서 고르고, 실패면 저장점만 되돌려 빈 칸으로 둔다(E5).
///   턴 지정([`super::run_pick`])이 켜져 있으면 줄이나 지정을 못 읽은 것은 기다림이다.
pub async fn pick_for_lease(tx: &mut sqlx::PgConnection, t: &Turn<'_>) -> sqlx::Result<LeasePick> {
    use super::measure::LeaseGap;
    use sqlx::Connection as _;
    let mut sp = tx.begin().await?;
    // X3 — 단계 고르기(스위치 기본 꺼짐). `on` 이면 그 답을 쓰고, 빈 목록·쓸 줄 없음이면 아래 정한 줄로 간다.
    let multi = super::cred_tier::multi_of(
        super::cred_tier::mode(),
        super::cred_tier::harness_pick_enabled(),
    );
    let mut route_now: Option<super::cred_route::Now> = None;
    // 어느 단계도 못 썼을 때 정한 줄의 판정을 마무리할 재료(기동 답과 같다). 그림자에서는 비워 둔다.
    let mut exhausted_rows = None;
    let tiered = match super::cred_tier::mode() {
        None => None,
        Some(mode) => {
            let pinned = super::device_pick::pinned_lease(
                &mut sp,
                t.agent_id,
                t.thread_root_id,
                t.lease_id,
                t.operator_id,
            )
            .await;
            match super::cred_tier::load_pinned(
                &mut sp,
                t.agent_id,
                t.thread_root_id,
                t.operator_id,
                t.channel_id,
                multi,
                pinned,
            )
            .await
            {
                Ok(Some(rows)) => {
                    // P2(s47) — 스레드 선호: 자격 선호(사람·에이전트가 고른 줄)는 ⓪ 로 단계를 건너뛰고, 스레드 모델의
                    // 하네스는 `T*` 안에서만 본다. 읽기는 안쪽 저장점이라 실패해도 이 발급을 깨뜨리지 않는다.
                    let mut pref = super::cred_tier::load_pref_or_none(
                        &mut sp,
                        t.agent_id,
                        t.thread_root_id,
                        multi,
                    )
                    .await?;
                    // 지정이 이 부름의 것인지는 임대의 부름으로 정확히 가른다. 못 읽으면 지정이 없는 것으로 보지 않고 기다린다.
                    if super::run_pick::on(t.agent_id) {
                        let mut inner = sp.begin().await?;
                        match super::run_pick::take_for_lease(
                            &mut inner,
                            t.agent_id,
                            t.thread_root_id,
                            t.lease_id,
                        )
                        .await
                        {
                            Ok(turn) => {
                                inner.commit().await?;
                                pref.turn = turn;
                                pref.unread = false;
                            }
                            Err(e) => {
                                inner.rollback().await?;
                                pref.turn = None;
                                pref.unread = true;
                                eprintln!(
                                    "front: turn credential pick failed ({})",
                                    crate::db_trace::kind(&e)
                                );
                            }
                        }
                    }
                    let (tier, pref_out) = super::cred_tier::pick_with(
                        &rows,
                        &pref,
                        t.operator_id,
                        Some(t.channel_id),
                    );
                    route_now = super::cred_route::now_of(&rows, &tier, &pref, pref_out);
                    super::measure::record(super::cred_tier::event(
                        t.agent_id,
                        Some(t.thread_root_id),
                        Some(t.lease_id),
                        mode,
                        &rows,
                        &tier,
                    ));
                    let on = mode == super::cred_tier::Mode::On;
                    if on && tier == super::cred_tier::Tier::Exhausted {
                        exhausted_rows = Some((rows, pref));
                    }
                    on.then_some(tier)
                }
                Ok(None) => None,
                Err(e) => {
                    sp.rollback().await?;
                    eprintln!(
                        "front: lease credential tier pick failed ({})",
                        crate::db_trace::kind(&e)
                    );
                    // 지정이 있는지도 모른 채 정한 줄로 돌지 않는다 — 지정을 못 읽은 것과 같이 기다린다.
                    if super::run_pick::on(t.agent_id) {
                        return Ok(LeasePick::Wait { t_star: 1 });
                    }
                    sp = tx.begin().await?;
                    None
                }
            }
        }
    };
    let mut picked_harness: Option<String> = None;
    let picked_res = match tiered {
        Some(super::cred_tier::Tier::Wait { t_star }) => {
            sp.commit().await?;
            return Ok(LeasePick::Wait { t_star });
        }
        // 「꼭 이 연결로」 — 줄을 비워 둔다. 턴 답도 같은 고르기로 거절하므로 턴은 다른 연결로 돌지 않는다.
        Some(super::cred_tier::Tier::Refused(m)) => {
            sp.commit().await?;
            return Ok(LeasePick::Gap {
                cause: LeaseGap::Refused,
                sub: m.tag(),
            });
        }
        // 단계 넘어감은 `route` 줄(바뀔 때만)로 남긴다(D9) — 여기서 `over` 는 쓰지 않는다.
        Some(super::cred_tier::Tier::Use {
            chosen, harness, ..
        }) => {
            picked_harness = multi.then_some(harness);
            Ok(Ok(chosen))
        }
        // 어느 단계도 못 쓰면 정한 줄 하나를 그대로 적는다 — 그 줄이 한도면 턴이 한도에 닿아 한도 대기 길이 받는다.
        // 다음 줄로 걷지 않는다: 단계 고르기가 이미 목록 전부를 못 쓴다고 봤다. 정한 줄이 다른 기기의 것이거나 모델과 안 맞으면
        // [`super::cred_tier::settle_exhausted`] 가 마무리한다.
        Some(super::cred_tier::Tier::Exhausted) | None => {
            super::agent_exec_credential::resolve_and_judge_on(
                &mut sp,
                t.agent_id,
                t.operator_id,
                Some(t.thread_root_id),
                Some(t.channel_id),
            )
            .await
            .map(|j| match exhausted_rows {
                Some((rows, pref)) => {
                    let (v, h) = super::cred_tier::settle_exhausted(
                        &rows,
                        &pref,
                        t.operator_id,
                        Some(t.channel_id),
                        j.verdict,
                    );
                    picked_harness = h.filter(|_| multi);
                    v
                }
                None => j.verdict,
            })
        }
    };
    let verdict = match picked_res {
        Ok(p) => p,
        Err(e) => {
            sp.rollback().await?;
            eprintln!(
                "front: lease credential pick failed ({})",
                crate::db_trace::kind(&e)
            );
            return Ok(LeasePick::Gap {
                cause: LeaseGap::NoteFailed,
                sub: "pick_error",
            });
        }
    };
    let id = match &verdict {
        Err(d) => {
            sp.commit().await?;
            return Ok(LeasePick::Gap {
                cause: LeaseGap::Refused,
                sub: d.code(),
            });
        }
        Ok(c) => match c.id() {
            Some(id) => id.to_owned(),
            None => {
                sp.commit().await?;
                return Ok(LeasePick::Gap {
                    cause: LeaseGap::Unset,
                    sub: "local_no_id",
                });
            }
        },
    };
    let noted = sqlx::query(super::agent_combo_credential::RECORD_LEASE_CREDENTIAL_SQL)
        .bind(t.lease_id)
        .bind(&id)
        .execute(&mut *sp)
        .await;
    if let Err(e) = noted {
        sp.rollback().await?;
        eprintln!(
            "front: lease credential not recorded ({})",
            crate::db_trace::kind(&e)
        );
        return Ok(LeasePick::Gap {
            cause: LeaseGap::NoteFailed,
            sub: "record_error",
        });
    }
    if let Some(h) = &picked_harness {
        let noted = sqlx::query(RECORD_LEASE_HARNESS_SQL)
            .bind(t.lease_id)
            .bind(h)
            .execute(&mut *sp)
            .await;
        if let Err(e) = noted {
            // 하네스를 못 적으면 칸을 비운다 — 러너는 정의의 첫 하네스로 돈다(X5c 의 「없으면 def.harness」).
            eprintln!(
                "front: lease harness not recorded ({})",
                crate::db_trace::kind(&e)
            );
            sp.rollback().await?;
            return Ok(LeasePick::Gap {
                cause: LeaseGap::NoteFailed,
                sub: "record_harness_error",
            });
        }
    }
    // P2 — 바뀔 때만 줄: 같은 (에이전트, 스레드)의 바로 앞 임대와 견준다. 안쪽 저장점에서 읽어 실패는 줄 없이 지나간다
    // (바깥 저장점을 깨뜨려 임대 발급이 실패하지 않게).
    let route = match route_now {
        Some(now) => {
            let mut inner = sp.begin().await?;
            match super::cred_route::prev_on(&mut inner, t).await {
                Ok(prev) => {
                    inner.commit().await?;
                    super::cred_route::route_of(&now, prev.as_ref())
                }
                Err(e) => {
                    inner.rollback().await?;
                    eprintln!(
                        "front: credential route prev read failed ({})",
                        crate::db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        None => None,
    };
    sp.commit().await?;
    Ok(LeasePick::Noted {
        id,
        harness: picked_harness,
        route,
    })
}

/// 지정·선호를 비켜 간 줄이 서기를 기다리는 가장 긴 시간. 넘으면 줄은 뒤에서 마저 서고 임대 답이 나간다.
const LINE_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// 커밋 뒤 — 빈 칸이면 그 길을 세고(X0), 단계·선호가 바뀌었으면 스레드에 한 줄 남긴다(실패는 로그 한 줄).
/// 지정한 연결·선호 종류를 비켜 간 줄은 **기다린다**([`super::cred_route::Route::before_start`]) — 부르는 쪽은 이 뒤에 임대를 답하므로,
/// 줄이 선 다음에 턴이 일을 시작한다. 그 밖의 줄은 요청 밖에서 선다.
pub async fn after_commit(t: &Turn<'_>, pick: LeasePick) {
    match pick {
        LeasePick::Gap { cause, sub } => {
            super::measure::lease_gap(t.agent_id, Some(t.lease_id), cause, sub);
        }
        // 발급이 되돌려서 여기 오지 않는다(임대가 없다).
        LeasePick::Wait { .. } => {}
        LeasePick::Noted {
            route: Some(route), ..
        } => {
            let Ok(rt) = tokio::runtime::Handle::try_current() else {
                return;
            };
            let (agent, lease) = (t.agent_id.to_owned(), t.lease_id.to_owned());
            let (channel, root) = (t.channel_id.to_owned(), t.thread_root_id.to_owned());
            let first = route.before_start();
            let line = rt.spawn(async move {
                super::cred_route::announce(&agent, &lease, &channel, &root, &route).await;
            });
            if first && tokio::time::timeout(LINE_WAIT, line).await.is_err() {
                eprintln!("front: credential route line is slow — the turn starts before it");
            }
        }
        LeasePick::Noted { route: None, .. } => {}
    }
}

/// 시험·도구용 — 한 tx 에서 고르고 적은 뒤 커밋하고, 자격 길 줄을 **기다려** 세운다. 적은 줄 id 를 돌려준다.
pub async fn pick_and_settle(pool: &sqlx::PgPool, t: &Turn<'_>) -> sqlx::Result<Option<String>> {
    let mut tx = pool.begin().await?;
    let pick = pick_for_lease(&mut tx, t).await?;
    tx.commit().await?;
    match pick {
        LeasePick::Noted { id, route, .. } => {
            if let Some(route) = route {
                super::cred_route::announce(
                    t.agent_id,
                    t.lease_id,
                    t.channel_id,
                    t.thread_root_id,
                    &route,
                )
                .await;
            }
            Ok(Some(id))
        }
        LeasePick::Gap { cause, sub } => {
            super::measure::lease_gap(t.agent_id, Some(t.lease_id), cause, sub);
            Ok(None)
        }
        LeasePick::Wait { .. } => Ok(None),
    }
}

/// 발급 때 고르기가 꺼진 서버(권한 없음)에서 발급된 임대 — 그 길을 센다(X0 E2 자리).
pub fn lease_pick_off(agent_id: &str, lease_id: &str) {
    super::measure::lease_gap(
        agent_id,
        Some(lease_id),
        super::measure::LeaseGap::SwitchOff,
        "lease_pick_off",
    );
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lease_answer_carries_harness_only_from_harness_pick() {
        let with = LeasePick::Noted {
            id: "c".into(),
            harness: Some("codex".into()),
            route: None,
        };
        assert_eq!(lease_harness(Some(&with)), Some("codex"));
        let without = LeasePick::Noted {
            id: "c".into(),
            harness: None,
            route: None,
        };
        assert_eq!(lease_harness(Some(&without)), None);
        assert_eq!(lease_harness(Some(&LeasePick::Wait { t_star: 1 })), None);
        assert_eq!(lease_harness(None), None);
    }
}
