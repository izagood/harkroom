//! 토큰 사용량을 한 수로 보여 줄 때의 고정 비율 — 단가 표가 아니다. 표시에만 쓰고 턴을 막는 데 쓰지 않는다.

/// 가중 비율(백분율) — input 1 · output 5 · cacheWrite 1.25 · cacheRead 0.1.
pub const WEIGHTS: [i64; 4] = [100, 500, 125, 10];

/// 가중 토큰의 100배(순수) — 나누기는 합에서 한 번 한다.
pub fn weighted(input: i64, output: i64, cache_write: i64, cache_read: i64) -> i64 {
    [input, output, cache_write, cache_read]
        .iter()
        .zip(WEIGHTS)
        .fold(0i64, |acc, (n, w)| acc.saturating_add(n.saturating_mul(w)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_of_token_has_its_weight() {
        assert_eq!(weighted(1, 0, 0, 0), 100);
        assert_eq!(weighted(0, 1, 0, 0), 500);
        assert_eq!(weighted(0, 0, 1, 0), 125);
        assert_eq!(weighted(0, 0, 0, 1), 10);
        assert_eq!(weighted(100, 20, 8, 1000) / 100, 100 + 100 + 10 + 100);
        assert_eq!(weighted(i64::MAX, 1, 0, 0), i64::MAX);
    }
}
