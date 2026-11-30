//! 기억 하이브리드 검색 — `memory.search`(recall 포함)가 낱말 결과에 벡터 결과(`agent_memory_chunk`, pgvector)를 섞는다.
//!
//! - 스위치 [`SWITCH_ENV`] 가 `on` 일 때만 돈다(기본 끔). 임베딩 설정이 없거나 조각 표·읽기 권한이 없으면 켜도 꺼진다(`main.rs`).
//! - 질의 임베딩은 [`Embedder::query`] 다 — 준비 전·0.8초 초과·실패면 `None` 이고, 그러면 **낱말 결과 그대로** 답한다.
//!   벡터 조회의 DB 오류도 같다(검색이 실패하지 않는다). 결과·지연은 `harkroom_embed_*{kind="query"}` 로 센다.
//! - 유사도(코사인, 벡터가 길이 1 이라 `1 - <=>`)가 [`MIN_SIM_ENV`] 기준값 밑인 조각은 버린다 — 엉뚱한 기억이 섞이지 않게.
//! - 섞는 법은 RRF(순위 역수 합, k=[`RRF_K`]): 낱말 점수와 코사인은 눈금이 달라 더할 수 없으니 **순위만** 쓴다. 두 목록 모두에
//!   든 기억이 위로 오고, 한쪽에만 있어도 그 목록 1등이면 올라온다. 벡터가 비면 순서가 낱말 순서와 같다.
//! - 질의 글·벡터·slug 는 로그에 남기지 않는다.
use crate::embed::Embedder;
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

pub const SWITCH_ENV: &str = "HARKROOM_MEMORY_HYBRID";
pub const MIN_SIM_ENV: &str = "HARKROOM_MEMORY_HYBRID_MIN_SIM";
/// 코사인 기준값 기본 — qa 비교로 다시 정한다.
pub const DEFAULT_MIN_SIM: f64 = 0.5;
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

/// 기준값 — 없거나 비면 기본, 0..=1 밖이거나 숫자가 아니면 `Err`.
pub fn min_sim(raw: Option<&str>) -> Result<f64, String> {
    match raw.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(DEFAULT_MIN_SIM),
        Some(v) => v
            .parse::<f64>()
            .ok()
            .filter(|f| (0.0..=1.0).contains(f))
            .ok_or_else(|| format!("{MIN_SIM_ENV} must be a number in 0..1")),
    }
}

pub struct Hybrid {
    pub embedder: Arc<Embedder>,
    pub min_sim: f64,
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

const VECTOR_SQL: &str = "select c.slug, max(1 - (c.embedding <=> $2::vector))::float8 as sim \
     from agent_memory_chunk c join agent_memory m on m.account_id = c.account_id and m.slug = c.slug \
     where c.account_id = $1::uuid and c.model = $3 and c.dim = $4 \
       and m.slug <> 'core' and m.flagged_at is null and ($5 or m.archived_at is null) \
       and (not $6 or m.kind <> 'journal') \
     group by c.slug having max(1 - (c.embedding <=> $2::vector)) >= $7 \
     order by sim desc, c.slug limit $8";

impl Hybrid {
    /// 뜻이 가까운 기억 `(slug, 유사도)` — 유사도 내림차순. 임베딩·DB 어느 쪽이든 실패하면 빈 목록(낱말만 쓴다).
    pub async fn vector_hits(
        &self,
        read: &PgPool,
        account_id: &str,
        text: &str,
        scope: Scope,
    ) -> Vec<(String, f64)> {
        let Some(v) = self.embedder.query(text).await else {
            return vec![];
        };
        let cfg = self.embedder.config();
        #[allow(clippy::cast_possible_wrap, clippy::cast_possible_truncation)]
        let rows = sqlx::query_as::<_, (String, f64)>(VECTOR_SQL)
            .bind(account_id)
            .bind(vector_literal(&v))
            .bind(&cfg.model)
            .bind(cfg.dim as i32)
            .bind(scope.include_archived)
            .bind(scope.recall)
            .bind(self.min_sim)
            .bind(POOL as i64)
            .fetch_all(read)
            .await;
        match rows {
            Ok(r) => r,
            Err(e) => {
                eprintln!(
                    "memory.search: vector lookup failed — word only ({})",
                    if e.as_database_error().is_some() {
                        "db"
                    } else {
                        "io"
                    }
                );
                vec![]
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
        }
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
    fn vector_literal_shape() {
        assert_eq!(vector_literal(&[0.5, -1.0, 0.25]), "[0.5,-1,0.25]");
    }
}
