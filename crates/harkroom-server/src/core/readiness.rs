//! 스위치가 켜졌는가와, 그 스위치가 쓰는 칸·함수를 이 서버가 쓸 수 있다고 확인했는가를 나눈다.
//!
//! 켜졌는데 확인이 끝나지 않았을 때([`Gate::Waiting`]) 무엇을 멈출지는 스위치마다 정한다
//! ([`super::grant_key`]·[`super::decide_stage`]·[`super::grant_place`]). 확인은 될 때까지 되풀이한다([`watch`]).
use std::future::Future;
use std::time::Duration;

/// 스위치 하나의 지금 상태. 한 판정 안에서는 한 번만 읽어 돌려 쓴다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// 꺼짐.
    Off,
    /// 켜졌지만 확인이 끝나지 않았다.
    Waiting,
    /// 켜졌고 쓸 수 있다.
    Open,
}

impl Gate {
    pub fn of(on: bool, ready: bool) -> Gate {
        match (on, ready) {
            (false, _) => Gate::Off,
            (true, false) => Gate::Waiting,
            (true, true) => Gate::Open,
        }
    }
}

pub const CHECK_EVERY: Duration = Duration::from_secs(60);

/// `check` 를 한 번 부르고, 모자라거나(빈 목록이 아니면) 실패하면 될 때까지 `every` 마다 뒤에서 되풀이한다.
pub async fn watch<F, Fut>(name: &'static str, every: Duration, check: F)
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: Future<Output = sqlx::Result<Vec<String>>> + Send,
{
    let mut said = String::new();
    if settled(name, &check, &mut said).await {
        return;
    }
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(every).await;
            if settled(name, &check, &mut said).await {
                return;
            }
        }
    });
}

/// 한 번 확인해 기록한다 — 끝났으면 참. 앞과 같은 까닭은 다시 적지 않는다.
async fn settled<F, Fut>(name: &str, check: &F, said: &mut String) -> bool
where
    F: Fn() -> Fut,
    Fut: Future<Output = sqlx::Result<Vec<String>>>,
{
    let why = match check().await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: {name} ready");
            return true;
        }
        Ok(m) => format!("missing {m:?}"),
        Err(e) => format!("check failed ({})", crate::db_trace::kind(&e)),
    };
    if why != *said {
        eprintln!("front: {name} not ready — {why}, checking again every minute");
        *said = why;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_is_not_off() {
        assert_eq!(Gate::of(false, false), Gate::Off);
        assert_eq!(Gate::of(false, true), Gate::Off);
        assert_eq!(Gate::of(true, false), Gate::Waiting);
        assert_eq!(Gate::of(true, true), Gate::Open);
    }
}
