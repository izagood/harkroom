//! 기억 하이브리드 검색 — `memory.search`(recall 포함)가 낱말 결과에 벡터 결과(`agent_memory_chunk`, pgvector)를 섞는다.
//!
//! - 스위치 [`SWITCH_ENV`] 가 `on` 일 때만 돈다(기본 끔). 임베딩 설정이 없거나 조각 표·읽기 권한이 없으면 켜도 꺼진다(`main.rs`).
//! - 질의 임베딩은 [`Embedder::query`] 다 — 준비 전·1.2초 초과·실패면 `None` 이고, 그러면 **낱말 결과 그대로** 답한다.
//!   벡터 조회의 DB 오류도 같다(검색이 실패하지 않는다). 결과·지연은 `harkroom_embed_*{kind="query"}` 로 센다.
//! - 유사도(코사인, 벡터가 길이 1 이라 `1 - <=>`)가 기준값 밑인 조각은 버린다 — 엉뚱한 기억이 섞이지 않게. 기준값은 턴마다
//!   자동으로 실리는 recall([`MIN_SIM_ENV`], 기본 0.5)과 에이전트가 직접 부르는 검색([`SEARCH_MIN_SIM_ENV`], 기본 0.45)이 따로다 —
//!   recall 은 묻지 않아도 실리니 잡음을 덜 받고, 직접 검색은 찾는 것이 분명하니 더 느슨하게 건진다.
//! - 섞는 법은 RRF(순위 역수 합, k=[`RRF_K`]): 낱말 점수와 코사인은 눈금이 달라 더할 수 없으니 **순위만** 쓴다. 두 목록 모두에
//!   든 기억이 위로 오고, 한쪽에만 있어도 그 목록 1등이면 올라온다. 벡터가 비면 순서가 낱말 순서와 같다.
//! - 낱말 답으로 돌아갈 때마다(임베딩 실패·벡터 조회 DB 오류) `harkroom_memory_search_fallbacks_total` 을 세고 `warn` 한 줄을
//!   남긴다([`crate::memory_search_metrics`]). 기준값 밑으로 버린 것 중 최고 유사도도 돌려준다(지표로만 쓴다).
//! - 질의 글·벡터·slug 는 로그에 남기지 않는다.
use crate::embed::Embedder;
use crate::embed_metrics::EmbedResult;
use crate::memory_search_metrics::{self as msm, Fallback, Mode, Phase};
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

pub const SWITCH_ENV: &str = "HARKROOM_MEMORY_HYBRID";
/// recall(턴 시작에 자동으로 실리는 것)의 기준값.
pub const MIN_SIM_ENV: &str = "HARKROOM_MEMORY_HYBRID_MIN_SIM";
/// 직접 `memory.search` 의 기준값.
pub const SEARCH_MIN_SIM_ENV: &str = "HARKROOM_MEMORY_HYBRID_SEARCH_MIN_SIM";
/// recall 코사인 기준값 기본 — 운영 hit 의 68% 가 0.50~0.60 에 몰려 있어 내리면 잡음이 는다.
pub const DEFAULT_MIN_SIM: f64 = 0.5;
/// 직접 검색 기준값 기본 — 운영에서 0.45~0.5 로 버린 최고값이 있던 검색 응답이 34% 였다(소유자 결정 2026-12-04).
pub const DEFAULT_SEARCH_MIN_SIM: f64 = 0.45;
/// RRF 상수 — 원 논문(Cormack 2009)의 값. 클수록 순위 차이가 덜 벌어진다.
pub const RRF_K: f64 = 60.0;
/// 섞기 전에 각 목록에서 가져오는 수.
pub const POOL: usize = 20;

/// 벡터 조회가 읽는 표 — 읽기 역할에 있어야 켜진다.
pub const HYBRID_PRIVILEGES: &[(&str, &str)] = &[("agent_memory_chunk", "SELECT")];

/// `on`·`1`·`true`(대소문자 무관)만 켬. 나머지·없음은 끔.
pub fn switch_on(raw: Option<&str>) -> bool {
    raw.map(|v| v.trim().to_ascii_lowercase())
        .is_some_and(|v| matches!(v.as_str(), "on" | "1" | "true"))
}

fn parse_min_sim(raw: Option<&str>, env: &str, default: f64) -> Result<f64, String> {
    match raw.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(default),
        Some(v) => v
            .parse::<f64>()
            .ok()
            .filter(|f| (0.0..=1.0).contains(f))
            .ok_or_else(|| format!("{env} must be a number in 0..1")),
    }
}

/// recall 기준값 — 없거나 비면 기본, 0..=1 밖이거나 숫자가 아니면 `Err`.
pub fn min_sim(raw: Option<&str>) -> Result<f64, String> {
    parse_min_sim(raw, MIN_SIM_ENV, DEFAULT_MIN_SIM)
}

/// 직접 검색 기준값 — 규칙은 [`min_sim`] 과 같다.
pub fn search_min_sim(raw: Option<&str>) -> Result<f64, String> {
    parse_min_sim(raw, SEARCH_MIN_SIM_ENV, DEFAULT_SEARCH_MIN_SIM)
}

pub struct Hybrid {
    pub embedder: Arc<Embedder>,
    /// recall 기준값.
    pub min_sim: f64,
    /// 직접 검색 기준값.
    pub search_min_sim: f64,
}

static HYBRID: OnceLock<Hybrid> = OnceLock::new();

/// 기동 때 한 번(`main.rs`).
pub fn enable(h: Hybrid) {
    let _ = HYBRID.set(h);
}

pub fn get() -> Option<&'static Hybrid> {
    HYBRID.get()
}

/// 어떤 기억을 벡터로 찾나.
#[derive(Debug, Clone, Copy)]
pub struct Scope {
    /// recall 은 journal 을 뺀다.
    pub recall: bool,
    pub include_archived: bool,
}

/// 기준값은 SQL 이 아니라 [`split_threshold`] 가 건다 — 유사도 내림차순 상위 [`POOL`] 개에서 기준값 이상만 남기는 것은
/// 「기준값 이상 중 상위 POOL 개」와 같은 집합·순서이고, 그 밑으로 버린 최고 유사도를 함께 얻는다.
const VECTOR_SQL: &str = "select c.slug, max(1 - (c.embedding <=> $2::vector))::float8 as sim \
     from agent_memory_chunk c join agent_memory m on m.account_id = c.account_id and m.slug = c.slug \
     where c.account_id = $1::uuid and c.model = $3 and c.dim = $4 \
       and m.slug <> 'core' and m.flagged_at is null and ($5 or m.archived_at is null) \
       and (not $6 or m.kind <> 'journal') \
     group by c.slug \
     order by sim desc, c.slug limit $7";

/// 벡터 단계 하나의 결과.
#[derive(Debug, Default)]
pub struct VectorOutcome {
    /// 기준값 이상 `(slug, 유사도)` — 유사도 내림차순.
    pub hits: Vec<(String, f64)>,
    /// 후보 안에서 기준값 밑이라 버린 것 중 최고 유사도.
    pub best_below: Option<f64>,
}

/// 유사도 내림차순 행을 기준값 이상(hit)과 그 밑의 최고값으로 가른다.
pub fn split_threshold(rows: Vec<(String, f64)>, min_sim: f64) -> VectorOutcome {
    let mut out = VectorOutcome::default();
    for (slug, sim) in rows {
        if sim >= min_sim {
            out.hits.push((slug, sim));
        } else if out.best_below.is_none_or(|b| sim > b) {
            out.best_below = Some(sim);
        }
    }
    out
}

fn embed_fallback(r: EmbedResult) -> Fallback {
    match r {
        EmbedResult::Timeout => Fallback::EmbedTimeout,
        EmbedResult::NotReady => Fallback::EmbedNotReady,
        _ => Fallback::EmbedError,
    }
}

impl Hybrid {
    /// 이 범위의 기준값 — recall 이면 [`Self::min_sim`], 직접 검색이면 [`Self::search_min_sim`].
    pub fn threshold(&self, scope: Scope) -> f64 {
        if scope.recall {
            self.min_sim
        } else {
            self.search_min_sim
        }
    }

    /// 뜻이 가까운 기억 `(slug, 유사도)` — 유사도 내림차순. 임베딩·DB 어느 쪽이든 실패하면 빈 목록(낱말만 쓴다) —
    /// 그때 폴백 계수기를 세고 `warn` 한 줄을 남긴다.
    pub async fn vector_hits(
        &self,
        read: &PgPool,
        account_id: &str,
        text: &str,
        scope: Scope,
    ) -> VectorOutcome {
        let mode = Mode::of(scope.recall);
        let t = Instant::now();
        let embedded = self.embedder.query_result(text).await;
        if !matches!(embedded, Err(EmbedResult::BadInput)) {
            msm::phase(mode, Phase::Embed, t.elapsed().as_secs_f64());
        }
        let v = match embedded {
            Ok(v) => v,
            // 빈 글은 보내지 않은 것이라 폴백으로 세지 않는다(낱말 쪽도 빈 질의는 일찍 끝난다).
            Err(EmbedResult::BadInput) => return VectorOutcome::default(),
            Err(r) => {
                msm::fallback(mode, embed_fallback(r));
                return VectorOutcome::default();
            }
        };
        let cfg = self.embedder.config();
        let t = Instant::now();
        #[allow(clippy::cast_possible_wrap, clippy::cast_possible_truncation)]
        let rows = sqlx::query_as::<_, (String, f64)>(VECTOR_SQL)
            .bind(account_id)
            .bind(vector_literal(&v))
            .bind(&cfg.model)
            .bind(cfg.dim as i32)
            .bind(scope.include_archived)
            .bind(scope.recall)
            .bind(POOL as i64)
            .fetch_all(read)
            .await;
        msm::phase(mode, Phase::Vector, t.elapsed().as_secs_f64());
        match rows {
            Ok(r) => split_threshold(r, self.threshold(scope)),
            Err(_) => {
                msm::fallback(mode, Fallback::VectorDb);
                VectorOutcome::default()
            }
        }
    }
}

/// pgvector 글자 꼴 `[a,b,…]`.
pub fn vector_literal(v: &[f32]) -> String {
    let mut s = String::with_capacity(v.len() * 10 + 2);
    s.push('[');
    for (i, x) in v.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&x.to_string());
    }
    s.push(']');
    s
}

/// RRF — `word`·`vector` 는 각각 순위 순서의 slug. 돌려주는 것은 섞인 순서(같은 점수면 낱말 순위가 앞선 쪽, 그다음 slug).
pub fn fuse(word: &[String], vector: &[String]) -> Vec<String> {
    let mut score: HashMap<&str, (f64, usize)> = HashMap::new();
    for (i, s) in word.iter().enumerate() {
        let e = score.entry(s.as_str()).or_insert((0.0, usize::MAX));
        e.0 += 1.0 / (RRF_K + (i + 1) as f64);
        e.1 = e.1.min(i);
    }
    for (i, s) in vector.iter().enumerate() {
        score.entry(s.as_str()).or_insert((0.0, usize::MAX)).0 += 1.0 / (RRF_K + (i + 1) as f64);
    }
    let mut out: Vec<(&str, f64, usize)> = score.into_iter().map(|(s, (f, w))| (s, f, w)).collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.2.cmp(&b.2)).then(a.0.cmp(b.0)));
    out.into_iter().map(|(s, _, _)| s.to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn switch_and_threshold() {
        assert!(!switch_on(None));
        for off in ["", "off", "0", "false", "yes"] {
            assert!(!switch_on(Some(off)), "{off}");
        }
        for on in ["on", "ON", " 1 ", "true"] {
            assert!(switch_on(Some(on)), "{on}");
        }
        assert_eq!(min_sim(None), Ok(DEFAULT_MIN_SIM));
        assert_eq!(min_sim(Some(" ")), Ok(DEFAULT_MIN_SIM));
        assert_eq!(min_sim(Some("0.62")), Ok(0.62));
        for bad in ["x", "-0.1", "1.5", "NaN"] {
            assert!(min_sim(Some(bad)).is_err(), "{bad}");
            let e = search_min_sim(Some(bad)).unwrap_err();
            assert!(e.starts_with(SEARCH_MIN_SIM_ENV), "{e}");
        }
        // 직접 검색은 따로 정하고 기본이 recall 보다 낮다.
        assert_eq!(search_min_sim(None), Ok(DEFAULT_SEARCH_MIN_SIM));
        assert_eq!(search_min_sim(Some("0.4")), Ok(0.4));
        const { assert!(DEFAULT_SEARCH_MIN_SIM < DEFAULT_MIN_SIM) };
    }

    #[test]
    fn threshold_follows_scope() {
        let h = Hybrid {
            embedder: Arc::new(Embedder::new(crate::embed::EmbedConfig {
                base: "http://127.0.0.1:9".into(),
                model: "t".into(),
                dim: 2,
            })),
            min_sim: 0.5,
            search_min_sim: 0.45,
        };
        let recall = Scope {
            recall: true,
            include_archived: false,
        };
        let search = Scope {
            recall: false,
            include_archived: false,
        };
        assert_eq!(h.threshold(recall), 0.5);
        assert_eq!(h.threshold(search), 0.45);
        // 0.47 은 직접 검색에만 실린다.
        let rows = || vec![("a".to_owned(), 0.47)];
        assert!(split_threshold(rows(), h.threshold(recall)).hits.is_empty());
        assert_eq!(split_threshold(rows(), h.threshold(search)).hits.len(), 1);
    }

    #[test]
    fn fuse_keeps_word_order_without_vectors() {
        let w = v(&["a", "b", "c"]);
        assert_eq!(fuse(&w, &[]), w);
    }

    #[test]
    fn fuse_lifts_items_in_both_lists() {
        // b 는 두 목록 모두 2등 → 1/62+1/62 > a(1/61) · d(1/61)
        let got = fuse(&v(&["a", "b", "c"]), &v(&["d", "b"]));
        assert_eq!(got, v(&["b", "a", "d", "c"]));
    }

    #[test]
    fn threshold_keeps_order_and_reports_best_dropped() {
        let rows = vec![
            ("a".to_owned(), 0.9),
            ("b".to_owned(), 0.5),
            ("c".to_owned(), 0.47),
            ("d".to_owned(), 0.2),
        ];
        let got = split_threshold(rows, 0.5);
        assert_eq!(got.hits, [("a".to_owned(), 0.9), ("b".to_owned(), 0.5)]);
        assert_eq!(got.best_below, Some(0.47));
        let none = split_threshold(vec![("a".to_owned(), 0.6)], 0.5);
        assert_eq!(none.best_below, None);
        assert!(split_threshold(vec![], 0.5).hits.is_empty());
    }

    #[test]
    fn embed_reasons_map_to_fallback_labels() {
        assert_eq!(embed_fallback(EmbedResult::Timeout), Fallback::EmbedTimeout);
        assert_eq!(
            embed_fallback(EmbedResult::NotReady),
            Fallback::EmbedNotReady
        );
        for r in [
            EmbedResult::Transport,
            EmbedResult::HttpError,
            EmbedResult::BadResponse,
        ] {
            assert_eq!(embed_fallback(r), Fallback::EmbedError);
        }
    }

    #[test]
    fn vector_literal_shape() {
        assert_eq!(vector_literal(&[0.5, -1.0, 0.25]), "[0.5,-1,0.25]");
    }
}
