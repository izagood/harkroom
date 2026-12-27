//! 「적어 놓고 같은 걸 또 적음」 지표(`/metrics` 에 `memory_search_metrics` 다음으로 싣는다). 둘 다 `loops::memory_embed` 가
//! 임베딩 직후 비동기로 센다 — 쓰기 경로(`memory.set`)는 이 모듈을 모른다.
//!
//! - `harkroom_new_memory_nearest_similarity` — 새 기억(새 slug)이 처음 임베딩될 때, 같은 계정의 보관 안 된 기존 기억 조각과의
//!   최고 코사인 유사도(새 기억 하나에 하나). `core`·숨긴 기억·자기 자신은 견주지 않는다. 0~1 을 0.05 칸 20개로 나눈다 —
//!   개선 전 값을 따로 근사 계산할 때도 같은 칸을 쓴다. 기준값(X)은 두지 않는다.
//! - `harkroom_new_memory_no_neighbor_total` — 견줄 기존 기억이 없어 유사도가 없던 새 기억 수.
//! - `harkroom_memory_rewrite_repeated_sentences` — 같은 slug 를 고쳐 쓴 것 하나에서, 앞 판에 이미 있던 문장(정규화 뒤 같음)을
//!   다시 붙인 수. 병합(`merge`)·되돌리기(`restore`)가 낀 고쳐 쓰기는 세지 않는다.
//!
//! **카디널리티**: 라벨은 `le` 뿐이다. 계정·slug·본문은 싣지 않는다. 계열은 처음부터 0 으로 싣는다.
use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Mutex;

/// 코사인 유사도 — 0.05 칸 20개(0.05 … 1.0). 음수는 첫 칸에 든다.
pub const SIM_BUCKETS: [f64; 20] = [
    0.05, 0.1, 0.15, 0.2, 0.25, 0.3, 0.35, 0.4, 0.45, 0.5, 0.55, 0.6, 0.65, 0.7, 0.75, 0.8, 0.85,
    0.9, 0.95, 1.0,
];
const SIM_LABELS: [&str; 20] = [
    "0.05", "0.1", "0.15", "0.2", "0.25", "0.3", "0.35", "0.4", "0.45", "0.5", "0.55", "0.6",
    "0.65", "0.7", "0.75", "0.8", "0.85", "0.9", "0.95", "1",
];
/// 고쳐 쓰기 하나에서 다시 붙인 문장 수.
pub const COUNT_BUCKETS: [f64; 7] = [0.0, 1.0, 2.0, 3.0, 5.0, 10.0, 20.0];
const COUNT_LABELS: [&str; 7] = ["0", "1", "2", "3", "5", "10", "20"];

/// 이보다 짧은 문장(정규화 뒤 글자 수)은 세지 않는다 — 「---」·「## 경위」 같은 틀 줄이 겹치는 것은 「또 적음」이 아니다.
pub const MIN_SENTENCE_CHARS: usize = 8;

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
            // 0.5 가 0.49999… 로 들어와도 같은 칸에 들게 아주 작은 여유를 둔다.
            if v <= *b + 1e-9 {
                self.counts[i] += 1;
            }
        }
        self.sum += v;
        self.total += 1;
    }
}

struct Reg {
    nearest: Hist<20>,
    no_neighbor: u64,
    repeated: Hist<7>,
}

static REG: Mutex<Reg> = Mutex::new(Reg {
    nearest: Hist::EMPTY,
    no_neighbor: 0,
    repeated: Hist::EMPTY,
});

fn reg() -> std::sync::MutexGuard<'static, Reg> {
    REG.lock().unwrap_or_else(|e| e.into_inner())
}

/// 새 기억 하나의 최고 유사도. `None` 은 견줄 기존 기억이 없었다.
pub fn new_memory(nearest: Option<f64>) {
    let mut r = reg();
    match nearest {
        Some(s) => r.nearest.observe(&SIM_BUCKETS, s),
        None => r.no_neighbor += 1,
    }
}

/// 고쳐 쓰기 하나에서 다시 붙인 문장 수.
pub fn rewrite(repeated: usize) {
    reg().repeated.observe(&COUNT_BUCKETS, repeated as f64);
}

/// 문장으로 자르고 정규화한다 — 줄마다, 줄 안에서는 `. `·`? `·`! `·`。` 뒤에서 자른다. 앞의 목록 표지(`-`·`*`·`·`·`1.`)와
/// 끝 문장부호를 떼고, 공백을 하나로 모으고, 소문자로 바꾼다. [`MIN_SENTENCE_CHARS`] 보다 짧은 것은 버린다.
pub fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut start = 0;
        let chars: Vec<(usize, char)> = line.char_indices().collect();
        for (k, &(i, c)) in chars.iter().enumerate() {
            let next_is_space = chars.get(k + 1).is_none_or(|&(_, n)| n.is_whitespace());
            let end = match c {
                '。' => true,
                '.' | '?' | '!' => next_is_space,
                _ => false,
            };
            if end {
                push(&mut out, &line[start..i + c.len_utf8()]);
                start = i + c.len_utf8();
            }
        }
        push(&mut out, &line[start..]);
    }
    out
}

fn push(out: &mut Vec<String>, raw: &str) {
    let mut s = raw.trim();
    // 목록 표지: `- `·`* `·`· `·`• `·`> `, 숫자 목록 `1. `·`1) `.
    loop {
        let t = s
            .trim_start_matches(['-', '*', '·', '•', '>', '#'])
            .trim_start();
        let digits = t.trim_start_matches(|c: char| c.is_ascii_digit());
        let t = if digits.len() < t.len() && (digits.starts_with(". ") || digits.starts_with(") "))
        {
            digits[1..].trim_start()
        } else {
            t
        };
        if t.len() == s.len() {
            break;
        }
        s = t;
    }
    let s = s.trim_end_matches(['.', '?', '!', '。', ' ']);
    let norm: String = s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if norm.chars().count() >= MIN_SENTENCE_CHARS {
        out.push(norm);
    }
}

/// 앞 판(`prev`)에 이미 있던 문장을 새 판(`next`)에 다시 붙인 수 — 문장마다 `max(0, 새 판 개수 − 앞 판 개수)` 를 앞 판에
/// 하나라도 있던 문장만 더한다. 처음 보는 문장·지운 문장·그대로 둔 문장은 세지 않는다.
pub fn repeated_sentences(prev: &str, next: &str) -> usize {
    let mut before: HashMap<String, usize> = HashMap::new();
    for s in sentences(prev) {
        *before.entry(s).or_default() += 1;
    }
    let mut after: HashMap<String, usize> = HashMap::new();
    for s in sentences(next) {
        *after.entry(s).or_default() += 1;
    }
    after
        .iter()
        .filter_map(|(s, &n)| before.get(s).map(|&b| n.saturating_sub(b)))
        .sum()
}

fn hist<const N: usize>(out: &mut String, name: &str, les: &[&str; N], h: &Hist<N>) {
    for (i, le) in les.iter().enumerate() {
        let _ = writeln!(out, "{name}_bucket{{le=\"{le}\"}} {}", h.counts[i]);
    }
    let _ = writeln!(out, "{name}_bucket{{le=\"+Inf\"}} {}", h.total);
    let _ = writeln!(out, "{name}_sum {}", h.sum);
    let _ = writeln!(out, "{name}_count {}", h.total);
}

pub fn render(out: &mut String) {
    let r = reg();
    let n = "harkroom_new_memory_nearest_similarity";
    let _ = writeln!(
        out,
        "# HELP {n} best cosine similarity of a new memory to the same account's existing memories\n# TYPE {n} histogram"
    );
    hist(out, n, &SIM_LABELS, &r.nearest);
    let n = "harkroom_new_memory_no_neighbor_total";
    let _ = writeln!(
        out,
        "# HELP {n} new memories with no existing memory to compare\n# TYPE {n} counter\n{n} {}",
        r.no_neighbor
    );
    let n = "harkroom_memory_rewrite_repeated_sentences";
    let _ = writeln!(
        out,
        "# HELP {n} sentences already in the previous version added again per rewrite\n# TYPE {n} histogram"
    );
    hist(out, n, &COUNT_LABELS, &r.repeated);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_value(out: &str, prefix: &str) -> f64 {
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
    fn series_start_at_zero_with_only_le_labels() {
        let out = snapshot();
        assert!(out.contains("# TYPE harkroom_new_memory_nearest_similarity histogram"));
        assert!(out.contains("# TYPE harkroom_new_memory_no_neighbor_total counter"));
        assert!(out.contains("# TYPE harkroom_memory_rewrite_repeated_sentences histogram"));
        for le in ["0.05", "0.5", "0.85", "1", "+Inf"] {
            assert!(out.contains(&format!(
                "harkroom_new_memory_nearest_similarity_bucket{{le=\"{le}\"}} "
            )));
        }
        assert_eq!(
            out.matches("harkroom_new_memory_nearest_similarity_bucket{")
                .count(),
            21,
            "0.05 칸 20개 + Inf"
        );
        for l in out.lines().filter(|l| !l.starts_with('#')) {
            if let (Some(a), Some(b)) = (l.find('{'), l.find('}')) {
                for kv in l[a + 1..b].split(',') {
                    assert_eq!(kv.split('=').next().unwrap(), "le", "{l}");
                }
            }
        }
        assert_eq!(SIM_BUCKETS.len(), SIM_LABELS.len());
        for (b, l) in SIM_BUCKETS.iter().zip(SIM_LABELS) {
            assert_eq!(b.to_string(), l, "칸 값과 이름이 같다");
        }
    }

    /// 지표는 프로세스에 하나라 늘어난 만큼만 본다.
    #[test]
    fn new_memory_cuts_at_point_05_steps_and_counts_no_neighbor() {
        let p50 = "harkroom_new_memory_nearest_similarity_bucket{le=\"0.5\"}";
        let p55 = "harkroom_new_memory_nearest_similarity_bucket{le=\"0.55\"}";
        let none = "harkroom_new_memory_no_neighbor_total ";
        let before = snapshot();
        new_memory(Some(0.53));
        new_memory(Some(0.5));
        new_memory(None);
        let after = snapshot();
        let d = |p: &str| line_value(&after, p) - line_value(&before, p);
        assert_eq!((d(p50), d(p55), d(none)), (1.0, 2.0, 1.0));
    }

    #[test]
    fn sentences_split_lines_and_enders_and_drop_markers() {
        assert_eq!(
            sentences(
                "- 머지는 래퍼로만 한다. 확인용으로도 누르지 않는다.\n## 경위\n1. 배포는 GitOps 로 나간다"
            ),
            [
                "머지는 래퍼로만 한다",
                "확인용으로도 누르지 않는다",
                "배포는 gitops 로 나간다"
            ]
        );
        // 소수점·경로의 점은 자르지 않는다. 짧은 틀 줄은 버린다.
        assert_eq!(
            sentences("v0.4.20 이상이 필요하다\n---\n- 짧음"),
            ["v0.4.20 이상이 필요하다"]
        );
    }

    #[test]
    fn repeated_counts_only_sentences_the_previous_version_had() {
        let prev = "- 머지는 래퍼로만 한다\n- 배포는 GitOps 로 나간다";
        // 같은 문장을 꾸밈만 바꿔 다시 붙임(1) + 새 문장(0).
        let next = "- 머지는 래퍼로만 한다\n- 배포는 GitOps 로 나간다\n* 머지는  래퍼로만 한다.\n- 새로 알게 된 사실이 있다";
        assert_eq!(repeated_sentences(prev, next), 1);
        // 그대로 두거나 지운 것은 세지 않는다.
        assert_eq!(repeated_sentences(prev, prev), 0);
        assert_eq!(repeated_sentences(prev, "- 머지는 래퍼로만 한다"), 0);
        // 앞 판에 이미 두 번 있던 문장은 세 번째부터 센다.
        let twice = "머지는 래퍼로만 한다\n머지는 래퍼로만 한다";
        assert_eq!(
            repeated_sentences(twice, &format!("{twice}\n머지는 래퍼로만 한다")),
            1
        );
    }

    #[test]
    fn rewrite_observes_counts() {
        let p0 = "harkroom_memory_rewrite_repeated_sentences_bucket{le=\"0\"}";
        let p2 = "harkroom_memory_rewrite_repeated_sentences_bucket{le=\"2\"}";
        let before = snapshot();
        rewrite(2);
        let after = snapshot();
        let d = |p: &str| line_value(&after, p) - line_value(&before, p);
        assert_eq!((d(p0), d(p2)), (0.0, 1.0));
    }
}
