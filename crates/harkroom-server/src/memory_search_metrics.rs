//! `memory.search`(recall 포함) 지표 — 하이브리드(낱말 + 벡터) 검색이 실제로 무엇을 실었는지와 처리 시간(`/metrics` 에
//! `embed_metrics` 다음으로 싣는다). `/mcp` HTTP 히스토그램은 SSE 와 모든 도구가 섞여 이 도구의 시간을 가를 수 없다.
//!
//! - `harkroom_memory_search_duration_seconds{mode,hybrid}` — 인자 판정을 지난 요청 하나의 처리 시간. `hybrid` 는 이 요청이
//!   벡터를 섞을 수 있었는지(`on`/`off`)다.
//! - `harkroom_memory_search_vector_hits{mode}` — 응답 하나에 `similarity` 가 실린 hit 수(벡터로 잡힌 것).
//! - `harkroom_memory_search_vector_only_hits{mode}` — 그중 낱말로는 안 잡히고 뜻으로만 잡힌 것의 수.
//!   두 히스토그램은 하이브리드가 켜져 벡터 단계를 탄 응답만 센다(낱말이 하나도 없어 일찍 끝난 응답은 뺀다).
//! - `harkroom_memory_search_similarity{mode}` — 실린 hit 하나하나의 유사도. 0.30~0.90 을 0.05 칸으로 나눠 기준값 근처를 가른다.
//! - `harkroom_memory_search_best_below_min_similarity{mode}` — 기준값 밑이라 버린 것 중 가장 높은 유사도(응답당 하나,
//!   벡터 후보 [`crate::core::mem_hybrid::POOL`] 개 안에 버린 것이 있을 때만). 기준값을 내렸을 때 무엇이 더 들어올지의 근거다.
//! - `harkroom_memory_search_fallbacks_total{mode,reason}` — 하이브리드가 켜졌는데 낱말 답으로 돌아간 횟수. 돌아갈 때마다
//!   `warn` 한 줄을 남긴다(질의 글·slug·계정은 남기지 않는다).
//!
//! - `harkroom_memory_search_phase_seconds{mode,phase}` — 요청 하나 안 단계별 시간. 총시간(`duration_seconds`)이 어디서
//!   나는지 가른다: `word`(낱말 후보 조회·순위) · `embed`(질의 임베딩, 시한 포함) · `vector`(벡터 조회 SQL) ·
//!   `reread`(뜻으로만 잡힌 기억 다시 읽기) · `record`(recall 의 `recordTop` 쓰기). 그 단계를 탄 요청만 센다.
//!
//! **카디널리티**: 라벨 값이 전부 고정 낱말이다(`mode` 2 · `hybrid` 2 · `reason` 5 · `phase` 5). 계정·slug·질의문은 싣지 않는다.
//! 계열은 처음부터 0 으로 싣는다.
use std::fmt::Write as _;
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// 러너가 턴마다 부르는 recall.
    Recall,
    /// 에이전트가 직접 부르는 보통 검색.
    Search,
}

impl Mode {
    const ALL: [Self; 2] = [Self::Recall, Self::Search];
    pub fn of(recall: bool) -> Self {
        if recall { Self::Recall } else { Self::Search }
    }
    fn word(self) -> &'static str {
        match self {
            Self::Recall => "recall",
            Self::Search => "search",
        }
    }
    fn i(self) -> usize {
        self as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fallback {
    /// 질의 임베딩이 1.2초 시한을 넘겼다.
    EmbedTimeout,
    /// 임베딩 서비스가 준비 전이다.
    EmbedNotReady,
    /// 임베딩 전송·HTTP·응답 모양 오류.
    EmbedError,
    /// 벡터 조회(`agent_memory_chunk`)의 DB 오류.
    VectorDb,
    /// 벡터로만 잡힌 기억을 다시 읽다 난 DB 오류.
    RereadDb,
}

impl Fallback {
    const ALL: [Self; 5] = [
        Self::EmbedTimeout,
        Self::EmbedNotReady,
        Self::EmbedError,
        Self::VectorDb,
        Self::RereadDb,
    ];
    fn word(self) -> &'static str {
        match self {
            Self::EmbedTimeout => "embed_timeout",
            Self::EmbedNotReady => "embed_not_ready",
            Self::EmbedError => "embed_error",
            Self::VectorDb => "vector_db",
            Self::RereadDb => "reread_db",
        }
    }
    fn i(self) -> usize {
        self as usize
    }
}

/// 요청 안 단계.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// 낱말 후보 조회와 순위.
    Word,
    /// 질의 임베딩(시한까지 기다린 시간 포함).
    Embed,
    /// 벡터 조회 SQL.
    Vector,
    /// 뜻으로만 잡힌 기억을 다시 읽기.
    Reread,
    /// recall 의 `recordTop` 쓰기.
    Record,
}

impl Phase {
    const ALL: [Self; 5] = [
        Self::Word,
        Self::Embed,
        Self::Vector,
        Self::Reread,
        Self::Record,
    ];
    fn word(self) -> &'static str {
        match self {
            Self::Word => "word",
            Self::Embed => "embed",
            Self::Vector => "vector",
            Self::Reread => "reread",
            Self::Record => "record",
        }
    }
    fn i(self) -> usize {
        self as usize
    }
}

/// 초.
pub const DURATION_BUCKETS: [f64; 12] = [
    0.01, 0.025, 0.05, 0.1, 0.2, 0.4, 0.6, 0.8, 1.0, 1.5, 2.5, 5.0,
];
const DURATION_LABELS: [&str; 12] = [
    "0.01", "0.025", "0.05", "0.1", "0.2", "0.4", "0.6", "0.8", "1", "1.5", "2.5", "5",
];
/// 응답 하나의 hit 수. 벡터 후보는 많아야 20 개다.
pub const COUNT_BUCKETS: [f64; 7] = [0.0, 1.0, 2.0, 3.0, 5.0, 10.0, 20.0];
const COUNT_LABELS: [&str; 7] = ["0", "1", "2", "3", "5", "10", "20"];
/// 코사인 유사도 — 0.30~0.90, 0.05 칸.
pub const SIM_BUCKETS: [f64; 13] = [
    0.3, 0.35, 0.4, 0.45, 0.5, 0.55, 0.6, 0.65, 0.7, 0.75, 0.8, 0.85, 0.9,
];
const SIM_LABELS: [&str; 13] = [
    "0.3", "0.35", "0.4", "0.45", "0.5", "0.55", "0.6", "0.65", "0.7", "0.75", "0.8", "0.85", "0.9",
];

#[derive(Clone, Copy)]
struct Hist<const N: usize> {
    counts: [u64; N],
    sum: f64,
    total: u64,
}

impl<const N: usize> Hist<N> {
    const EMPTY: Self = Self {
        counts: [0; N],
        sum: 0.0,
        total: 0,
    };
    fn observe(&mut self, buckets: &[f64; N], v: f64) {
        for (i, b) in buckets.iter().enumerate() {
            // 유사도 칸은 소수라 0.5 가 0.49999… 로 들어와도 같은 칸에 들게 아주 작은 여유를 둔다.
            if v <= *b + 1e-9 {
                self.counts[i] += 1;
            }
        }
        self.sum += v;
        self.total += 1;
    }
}

struct Reg {
    /// `[mode][hybrid off/on]`.
    duration: [[Hist<12>; 2]; 2],
    /// `[mode][phase]`.
    phase: [[Hist<12>; 5]; 2],
    vector_hits: [Hist<7>; 2],
    vector_only: [Hist<7>; 2],
    similarity: [Hist<13>; 2],
    best_below: [Hist<13>; 2],
    /// `[mode][reason]`.
    fallbacks: [[u64; 5]; 2],
}

static REG: Mutex<Reg> = Mutex::new(Reg {
    duration: [[Hist::EMPTY; 2]; 2],
    phase: [[Hist::EMPTY; 5]; 2],
    vector_hits: [Hist::EMPTY; 2],
    vector_only: [Hist::EMPTY; 2],
    similarity: [Hist::EMPTY; 2],
    best_below: [Hist::EMPTY; 2],
    fallbacks: [[0; 5]; 2],
});

fn reg() -> std::sync::MutexGuard<'static, Reg> {
    REG.lock().unwrap_or_else(|e| e.into_inner())
}

/// 요청 하나의 처리 시간.
pub fn duration(mode: Mode, hybrid: bool, secs: f64) {
    reg().duration[mode.i()][usize::from(hybrid)].observe(&DURATION_BUCKETS, secs);
}

/// 요청 안 한 단계의 시간.
pub fn phase(mode: Mode, phase: Phase, secs: f64) {
    reg().phase[mode.i()][phase.i()].observe(&DURATION_BUCKETS, secs);
}

/// 벡터 단계를 탄 응답 하나 — `attached` 는 실린 hit 마다 `(similarity, 뜻으로만 잡혔나)`, `best_below` 는 기준값 밑으로
/// 버린 최고 유사도.
pub fn response(mode: Mode, attached: &[(Option<f64>, bool)], best_below: Option<f64>) {
    let mut r = reg();
    let m = mode.i();
    let mut vector = 0u32;
    let mut only = 0u32;
    for (sim, vector_only) in attached {
        if let Some(s) = sim {
            vector += 1;
            r.similarity[m].observe(&SIM_BUCKETS, *s);
            if *vector_only {
                only += 1;
            }
        }
    }
    r.vector_hits[m].observe(&COUNT_BUCKETS, f64::from(vector));
    r.vector_only[m].observe(&COUNT_BUCKETS, f64::from(only));
    if let Some(b) = best_below {
        r.best_below[m].observe(&SIM_BUCKETS, b);
    }
}

/// 하이브리드가 낱말 답으로 돌아갔다 — 계수기 하나 + `warn` 한 줄(질의 글·slug·계정은 싣지 않는다).
pub fn fallback(mode: Mode, reason: Fallback) {
    reg().fallbacks[mode.i()][reason.i()] += 1;
    eprintln!("{}", fallback_line(mode, reason));
}

fn fallback_line(mode: Mode, reason: Fallback) -> String {
    format!(
        "warn: memory.search hybrid fell back to word only (mode={} reason={})",
        mode.word(),
        reason.word()
    )
}

fn hist<const N: usize>(out: &mut String, name: &str, labels: &str, les: &[&str; N], h: &Hist<N>) {
    for (i, le) in les.iter().enumerate() {
        let _ = writeln!(out, "{name}_bucket{{{labels},le=\"{le}\"}} {}", h.counts[i]);
    }
    let _ = writeln!(out, "{name}_bucket{{{labels},le=\"+Inf\"}} {}", h.total);
    let _ = writeln!(out, "{name}_sum{{{labels}}} {}", h.sum);
    let _ = writeln!(out, "{name}_count{{{labels}}} {}", h.total);
}

pub fn render(out: &mut String) {
    let r = reg();
    let n = "harkroom_memory_search_duration_seconds";
    let _ = writeln!(
        out,
        "# HELP {n} memory.search handling time by mode and hybrid\n# TYPE {n} histogram"
    );
    for mode in Mode::ALL {
        for (h, word) in ["off", "on"].iter().enumerate() {
            let l = format!("mode=\"{}\",hybrid=\"{word}\"", mode.word());
            hist(out, n, &l, &DURATION_LABELS, &r.duration[mode.i()][h]);
        }
    }
    let n = "harkroom_memory_search_phase_seconds";
    let _ = writeln!(
        out,
        "# HELP {n} memory.search time per phase inside one request\n# TYPE {n} histogram"
    );
    for mode in Mode::ALL {
        for p in Phase::ALL {
            let l = format!("mode=\"{}\",phase=\"{}\"", mode.word(), p.word());
            hist(out, n, &l, &DURATION_LABELS, &r.phase[mode.i()][p.i()]);
        }
    }
    for (n, help, rows) in [
        (
            "harkroom_memory_search_vector_hits",
            "hits with similarity per hybrid response",
            &r.vector_hits,
        ),
        (
            "harkroom_memory_search_vector_only_hits",
            "hits found by meaning only (not by words) per hybrid response",
            &r.vector_only,
        ),
    ] {
        let _ = writeln!(out, "# HELP {n} {help}\n# TYPE {n} histogram");
        for mode in Mode::ALL {
            let l = format!("mode=\"{}\"", mode.word());
            hist(out, n, &l, &COUNT_LABELS, &rows[mode.i()]);
        }
    }
    for (n, help, rows) in [
        (
            "harkroom_memory_search_similarity",
            "similarity of each attached vector hit",
            &r.similarity,
        ),
        (
            "harkroom_memory_search_best_below_min_similarity",
            "best similarity dropped under the threshold per hybrid response",
            &r.best_below,
        ),
    ] {
        let _ = writeln!(out, "# HELP {n} {help}\n# TYPE {n} histogram");
        for mode in Mode::ALL {
            let l = format!("mode=\"{}\"", mode.word());
            hist(out, n, &l, &SIM_LABELS, &rows[mode.i()]);
        }
    }
    let n = "harkroom_memory_search_fallbacks_total";
    let _ = writeln!(
        out,
        "# HELP {n} hybrid searches that fell back to the word answer\n# TYPE {n} counter"
    );
    for mode in Mode::ALL {
        for reason in Fallback::ALL {
            let _ = writeln!(
                out,
                "{n}{{mode=\"{}\",reason=\"{}\"}} {}",
                mode.word(),
                reason.word(),
                r.fallbacks[mode.i()][reason.i()]
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_value(out: &str, prefix: &str) -> u64 {
        out.lines()
            .find(|l| l.starts_with(prefix))
            .and_then(|l| l.rsplit(' ').next()?.parse().ok())
            .unwrap_or_else(|| panic!("{prefix} in {out}"))
    }

    fn snapshot() -> String {
        let mut s = String::new();
        render(&mut s);
        s
    }

    #[test]
    fn every_series_is_rendered_from_zero_with_closed_labels() {
        let out = snapshot();
        for name in [
            "harkroom_memory_search_duration_seconds",
            "harkroom_memory_search_phase_seconds",
            "harkroom_memory_search_vector_hits",
            "harkroom_memory_search_vector_only_hits",
            "harkroom_memory_search_similarity",
            "harkroom_memory_search_best_below_min_similarity",
        ] {
            assert!(out.contains(&format!("# TYPE {name} histogram")), "{name}");
        }
        assert!(out.contains("# TYPE harkroom_memory_search_fallbacks_total counter"));
        for mode in ["recall", "search"] {
            for hybrid in ["on", "off"] {
                assert!(out.contains(&format!(
                    "harkroom_memory_search_duration_seconds_bucket{{mode=\"{mode}\",hybrid=\"{hybrid}\",le=\"0.8\"}} "
                )));
            }
            for le in ["0.45", "0.5", "0.55"] {
                assert!(out.contains(&format!(
                    "harkroom_memory_search_similarity_bucket{{mode=\"{mode}\",le=\"{le}\"}} "
                )));
            }
        }
        for mode in ["recall", "search"] {
            for phase in ["word", "embed", "vector", "reread", "record"] {
                assert!(out.contains(&format!(
                    "harkroom_memory_search_phase_seconds_count{{mode=\"{mode}\",phase=\"{phase}\"}} "
                )));
            }
        }
        assert_eq!(
            out.matches("harkroom_memory_search_phase_seconds_count{")
                .count(),
            10,
            "단계 계열 수가 닫혀 있다"
        );
        assert_eq!(
            out.matches("harkroom_memory_search_fallbacks_total{")
                .count(),
            10,
            "계열 수가 닫혀 있다"
        );
        // 라벨 키는 mode·hybrid·reason·phase·le 뿐이다(계정·slug·질의문 없음).
        for l in out.lines().filter(|l| !l.starts_with('#')) {
            let labels = &l[l.find('{').unwrap() + 1..l.find('}').unwrap()];
            for kv in labels.split(',') {
                let k = kv.split('=').next().unwrap();
                assert!(
                    ["mode", "hybrid", "reason", "phase", "le"].contains(&k),
                    "{l}"
                );
            }
        }
        assert_eq!(SIM_BUCKETS.len(), SIM_LABELS.len());
        assert!(crate::core::mem_hybrid::POOL as f64 <= *COUNT_BUCKETS.last().unwrap());
    }

    /// 지표는 프로세스에 하나라 옆 시험도 센다 — 늘어난 만큼만 본다(search 모드는 이 시험만 쓴다).
    #[test]
    fn response_counts_vector_and_meaning_only_hits_and_cuts_similarity_near_threshold() {
        let before = snapshot();
        let v = |o: &str, p: &str| line_value(o, p);
        let p_only1 = "harkroom_memory_search_vector_only_hits_bucket{mode=\"search\",le=\"1\"}";
        let p_only0 = "harkroom_memory_search_vector_only_hits_bucket{mode=\"search\",le=\"0\"}";
        let p_hits2 = "harkroom_memory_search_vector_hits_bucket{mode=\"search\",le=\"2\"}";
        let p_hits1 = "harkroom_memory_search_vector_hits_bucket{mode=\"search\",le=\"1\"}";
        let p_s45 = "harkroom_memory_search_similarity_bucket{mode=\"search\",le=\"0.45\"}";
        let p_s50 = "harkroom_memory_search_similarity_bucket{mode=\"search\",le=\"0.5\"}";
        let p_s55 = "harkroom_memory_search_similarity_bucket{mode=\"search\",le=\"0.55\"}";
        let p_b45 =
            "harkroom_memory_search_best_below_min_similarity_bucket{mode=\"search\",le=\"0.45\"}";
        let p_b50 =
            "harkroom_memory_search_best_below_min_similarity_bucket{mode=\"search\",le=\"0.5\"}";
        // 실린 셋: 낱말+벡터(0.53) · 뜻으로만(0.5) · 낱말만(None). 버린 최고는 0.47.
        response(
            Mode::Search,
            &[(Some(0.53), false), (Some(0.5), true), (None, false)],
            Some(0.47),
        );
        let after = snapshot();
        let d = |p: &str| v(&after, p) - v(&before, p);
        assert_eq!(d(p_hits2), 1, "벡터 hit 2");
        assert_eq!(d(p_hits1), 0);
        assert_eq!(d(p_only1), 1, "뜻으로만 1");
        assert_eq!(d(p_only0), 0);
        assert_eq!(
            (d(p_s45), d(p_s50), d(p_s55)),
            (0, 1, 2),
            "0.5 와 0.53 이 칸을 가른다"
        );
        assert_eq!((d(p_b45), d(p_b50)), (0, 1), "버린 최고 0.47");
    }

    #[test]
    fn fallback_counts_by_reason_and_the_warn_line_has_no_query() {
        let p = "harkroom_memory_search_fallbacks_total{mode=\"search\",reason=\"reread_db\"}";
        let before = line_value(&snapshot(), p);
        fallback(Mode::Search, Fallback::RereadDb);
        assert_eq!(line_value(&snapshot(), p), before + 1);
        assert_eq!(
            fallback_line(Mode::Recall, Fallback::EmbedTimeout),
            "warn: memory.search hybrid fell back to word only (mode=recall reason=embed_timeout)"
        );
    }

    #[test]
    fn phase_counts_only_its_own_series() {
        let p = "harkroom_memory_search_phase_seconds_count{mode=\"search\",phase=\"embed\"}";
        let q = "harkroom_memory_search_phase_seconds_count{mode=\"search\",phase=\"vector\"}";
        let b = "harkroom_memory_search_phase_seconds_bucket{mode=\"search\",phase=\"embed\",le=\"0.8\"}";
        let c =
            "harkroom_memory_search_phase_seconds_bucket{mode=\"search\",phase=\"embed\",le=\"1\"}";
        let before = snapshot();
        phase(Mode::Search, Phase::Embed, 0.9);
        let after = snapshot();
        let d = |k: &str| line_value(&after, k) - line_value(&before, k);
        assert_eq!((d(p), d(q)), (1, 0));
        assert_eq!((d(b), d(c)), (0, 1), "0.9초는 0.8 칸 밖·1 칸 안");
    }

    #[test]
    fn duration_splits_hybrid_on_and_off() {
        let p = "harkroom_memory_search_duration_seconds_count{mode=\"search\",hybrid=\"off\"}";
        let q = "harkroom_memory_search_duration_seconds_count{mode=\"search\",hybrid=\"on\"}";
        let (a, b) = {
            let s = snapshot();
            (line_value(&s, p), line_value(&s, q))
        };
        duration(Mode::Search, false, 0.03);
        let s = snapshot();
        assert_eq!((line_value(&s, p), line_value(&s, q)), (a + 1, b));
    }
}
