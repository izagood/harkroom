//! 임베딩 요청 지표 — 결과별 카운터와 지연 히스토그램(`/metrics` 에 `http_metrics` 다음으로 싣는다).
//!
//! - `harkroom_embed_requests_total{kind,result}` — `kind` 는 `query`(검색 질의 하나)·`batch`(채우기 루프의 일괄).
//!   `result` 는 [`EmbedResult`] 의 낱말 일곱 개다. 질의는 `ok` 가 아니면 모두 낱말 검색으로 떨어진 것이다.
//! - `harkroom_embed_request_duration_seconds{kind}` — 실제로 서비스에 보낸 요청만(준비 전·빈 입력은 보내지 않았으니 뺀다).
//!   시한을 넘긴 요청은 시한 언저리 값으로 들어간다. 버킷에 질의 시한(1.2초)과 일괄 시한(30초)이 그대로 있다.
//!
//! **카디널리티**: 라벨 값이 전부 고정 낱말이라 계열 수는 2 × 7(카운터) + 2(히스토그램)로 닫혀 있다. 글·주소·모델은 싣지 않는다.
//! 계열은 처음부터 0 으로 싣는다 — 한 번도 안 난 결과도 `rate()`·`increase()` 가 빈 값 대신 0 을 준다.
use std::fmt::Write as _;
use std::sync::Mutex;

/// 초. 질의 시한 1.2·일괄 시한 30 이 경계로 들어 있다.
pub const BUCKETS: [f64; 14] = [
    0.025, 0.05, 0.1, 0.2, 0.4, 0.6, 0.8, 1.0, 1.2, 2.5, 5.0, 10.0, 20.0, 30.0,
];
const BUCKET_LABELS: [&str; 14] = [
    "0.025", "0.05", "0.1", "0.2", "0.4", "0.6", "0.8", "1", "1.2", "2.5", "5", "10", "20", "30",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedKind {
    Query,
    Batch,
}

impl EmbedKind {
    const ALL: [Self; 2] = [Self::Query, Self::Batch];
    fn word(self) -> &'static str {
        match self {
            Self::Query => "query",
            Self::Batch => "batch",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedResult {
    Ok,
    /// 서비스가 준비 전이라 보내지 않았다.
    NotReady,
    Timeout,
    /// 연결·전송 실패.
    Transport,
    /// 2xx 가 아닌 HTTP 응답.
    HttpError,
    /// 모양·개수·차원이 어긋난 응답.
    BadResponse,
    /// 빈 입력·개수 초과라 보내지 않았다.
    BadInput,
}

impl EmbedResult {
    const ALL: [Self; 7] = [
        Self::Ok,
        Self::NotReady,
        Self::Timeout,
        Self::Transport,
        Self::HttpError,
        Self::BadResponse,
        Self::BadInput,
    ];
    fn word(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::NotReady => "not_ready",
            Self::Timeout => "timeout",
            Self::Transport => "transport",
            Self::HttpError => "http_error",
            Self::BadResponse => "bad_response",
            Self::BadInput => "bad_input",
        }
    }
}

#[derive(Clone, Copy)]
struct Hist {
    counts: [u64; 14],
    sum: f64,
    total: u64,
}

const EMPTY: Hist = Hist {
    counts: [0; 14],
    sum: 0.0,
    total: 0,
};

struct Reg {
    /// `[kind][result]`.
    results: [[u64; 7]; 2],
    /// `[kind]`.
    latency: [Hist; 2],
}

static REG: Mutex<Reg> = Mutex::new(Reg {
    results: [[0; 7]; 2],
    latency: [EMPTY; 2],
});

fn idx<T: PartialEq + Copy>(all: &[T], v: T) -> usize {
    all.iter().position(|x| *x == v).unwrap_or(0)
}

/// 요청 하나의 끝. `secs` 는 보낸 요청만 준다(보내지 않았으면 `None`).
pub fn record(kind: EmbedKind, result: EmbedResult, secs: Option<f64>) {
    let (k, r) = (idx(&EmbedKind::ALL, kind), idx(&EmbedResult::ALL, result));
    let mut reg = REG.lock().unwrap_or_else(|e| e.into_inner());
    reg.results[k][r] += 1;
    if let Some(secs) = secs {
        let h = &mut reg.latency[k];
        for (i, b) in BUCKETS.iter().enumerate() {
            if secs <= *b {
                h.counts[i] += 1;
            }
        }
        h.sum += secs;
        h.total += 1;
    }
}

pub fn render(out: &mut String) {
    let reg = REG.lock().unwrap_or_else(|e| e.into_inner());
    out.push_str("# HELP harkroom_embed_requests_total embedding requests by kind and result\n# TYPE harkroom_embed_requests_total counter\n");
    for (k, kind) in EmbedKind::ALL.iter().enumerate() {
        for (r, result) in EmbedResult::ALL.iter().enumerate() {
            let _ = writeln!(
                out,
                "harkroom_embed_requests_total{{kind=\"{}\",result=\"{}\"}} {}",
                kind.word(),
                result.word(),
                reg.results[k][r]
            );
        }
    }
    out.push_str("# HELP harkroom_embed_request_duration_seconds embedding request duration (sent requests only)\n# TYPE harkroom_embed_request_duration_seconds histogram\n");
    for (k, kind) in EmbedKind::ALL.iter().enumerate() {
        let l = format!("kind=\"{}\"", kind.word());
        let h = &reg.latency[k];
        for (i, le) in BUCKET_LABELS.iter().enumerate() {
            let _ = writeln!(
                out,
                "harkroom_embed_request_duration_seconds_bucket{{{l},le=\"{le}\"}} {}",
                h.counts[i]
            );
        }
        let _ = writeln!(
            out,
            "harkroom_embed_request_duration_seconds_bucket{{{l},le=\"+Inf\"}} {}",
            h.total
        );
        let _ = writeln!(
            out,
            "harkroom_embed_request_duration_seconds_sum{{{l}}} {}",
            h.sum
        );
        let _ = writeln!(
            out,
            "harkroom_embed_request_duration_seconds_count{{{l}}} {}",
            h.total
        );
    }
}

/// 시험용 — 한 계열의 지금 값.
#[cfg(test)]
pub(crate) fn count(kind: EmbedKind, result: EmbedResult) -> u64 {
    let reg = REG.lock().unwrap_or_else(|e| e.into_inner());
    reg.results[idx(&EmbedKind::ALL, kind)][idx(&EmbedResult::ALL, result)]
}

/// 시험용 — 한 종류의 히스토그램 (`le` 버킷 값, 총수).
#[cfg(test)]
pub(crate) fn latency(kind: EmbedKind, le: f64) -> (u64, u64) {
    let reg = REG.lock().unwrap_or_else(|e| e.into_inner());
    let h = &reg.latency[idx(&EmbedKind::ALL, kind)];
    let i = BUCKETS.iter().position(|b| *b == le).expect("bucket");
    (h.counts[i], h.total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_series_is_rendered_from_zero_and_buckets_hold_the_timeouts() {
        let mut out = String::new();
        render(&mut out);
        for kind in ["query", "batch"] {
            for result in [
                "ok",
                "not_ready",
                "timeout",
                "transport",
                "http_error",
                "bad_response",
                "bad_input",
            ] {
                assert!(
                    out.contains(&format!(
                        "harkroom_embed_requests_total{{kind=\"{kind}\",result=\"{result}\"}} "
                    )),
                    "{kind}/{result} in {out}"
                );
            }
            for le in ["0.8", "30", "+Inf"] {
                assert!(
                    out.contains(&format!(
                        "harkroom_embed_request_duration_seconds_bucket{{kind=\"{kind}\",le=\"{le}\"}} "
                    )),
                    "{kind} le={le} in {out}"
                );
            }
        }
        assert_eq!(
            out.matches("harkroom_embed_requests_total{").count(),
            14,
            "계열 수가 닫혀 있다"
        );
        assert!(BUCKETS.contains(&crate::embed::QUERY_TIMEOUT.as_secs_f64()));
        assert!(BUCKETS.contains(&crate::embed::BATCH_TIMEOUT.as_secs_f64()));
    }
}
