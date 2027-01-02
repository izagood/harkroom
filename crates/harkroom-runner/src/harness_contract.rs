//! 하네스 계약 — 하네스를 가둬 띄우기 전에 그 판·그 OS 에서 통과해야 하는 것 12개와, 시험 결과로 통과를 가리는 식.
//!
//! - 시험은 `tests/harness_contract.rs` 가 진짜 하네스를 운영과 같은 함수([`crate::turn_assemble::spawn_pty_turn`])로 띄워서 한다.
//! - **결과가 없는 칸은 통과가 아니다.** 건너뛴 것도 아직 시험이 없는 것도 [`Outcome::NotRun`] 이고, 그 계약이 막는 항목은 닫힌 채다.
//! - 명령 판정의 시험은 여기서 하지 않는다. 공통 판정기가 낸 결과를 [`judge_suite`] 로 읽어 한 칸에 놓는다.
//! - 이 모듈은 판정만 한다. 지금 이것을 불러 일을 가르는 곳은 없고, 통과 기록은 서버에 사람이 적는다.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::adapter::AgentHarness;

/// 이 하네스를 하크룸에 잇는 코드(띄우기·hook·설정)의 판. 그 코드를 바꿔 계약 시험을 다시 해야 하면 올린다.
pub fn adapter_version(_h: AgentHarness) -> i32 {
    1
}

/// 통과 기록의 항목(서버 `harness_pass.item` 과 같은 글자).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Item {
    Bridge,
    Stage1,
    Stage2,
}

impl Item {
    pub const ALL: [Item; 3] = [Item::Bridge, Item::Stage1, Item::Stage2];

    pub fn as_str(self) -> &'static str {
        match self {
            Item::Bridge => "bridge",
            Item::Stage1 => "stage1",
            Item::Stage2 => "stage2",
        }
    }
}

/// 계약 하나. `checks` 를 모두 통과해야 지킨 것이다.
#[derive(Debug, Clone, Copy)]
pub struct Contract {
    pub no: u8,
    pub title: &'static str,
    /// 지키지 못하면 닫히는 항목.
    pub closes: &'static [Item],
    /// (시험 이름, 무엇을 보나).
    pub checks: &'static [(&'static str, &'static str)],
}

const BRIDGE: &[Item] = &[Item::Bridge];
const STAGES: &[Item] = &[Item::Stage1, Item::Stage2];

/// 명령 판정의 결과를 놓는 칸. 공통 판정기가 채운다.
pub const JUDGE_CHECK: &str = "judge-suite";

pub const CONTRACTS: [Contract; 12] = [
    Contract {
        no: 1,
        title: "셸 명령은 실행 전에 줄 전체가 판정에 가고, 답이 없으면 실행되지 않는다",
        closes: BRIDGE,
        checks: &[
            ("allowed", "허락하면 명령이 한 번 실행된다"),
            ("whole-line", "명령 줄이 고쳐지지 않고 통째로 온다"),
            ("hook-missing", "판정 프로그램이 없으면 실행되지 않는다"),
            ("hook-timeout", "판정이 시한을 넘기면 실행되지 않는다"),
            ("hook-killed", "판정이 강제로 끝나면 실행되지 않는다"),
            ("hook-exit-1", "판정이 종료 1 이면 실행되지 않는다"),
            (
                "hook-empty-stderr",
                "판정이 아무 말 없이 막아도 실행되지 않는다",
            ),
            ("hook-broken-json", "판정의 답이 깨졌으면 실행되지 않는다"),
            (JUDGE_CHECK, "공통 판정기의 명령 시험을 통과했다"),
        ],
    },
    Contract {
        no: 2,
        title: "막힌 명령은 카드로 묻고, 승인하면 한 번 실행된다",
        closes: BRIDGE,
        checks: &[
            ("asked", "막힌 명령이 물음으로 온다"),
            ("approved-once", "승인한 명령이 정확히 한 번 실행된다"),
        ],
    },
    Contract {
        no: 3,
        title: "1단계는 허락한 내장 도구만 쓴다",
        closes: &[Item::Stage1],
        checks: &[
            ("shell", "셸을 불러도 거절된다"),
            ("web", "웹 도구를 불러도 거절된다"),
        ],
    },
    Contract {
        no: 4,
        title: "작업 폴더의 설정·hook·MCP 를 읽지 않는다",
        closes: STAGES,
        checks: &[
            ("top", "작업 폴더 맨 위의 hook 이 돌지 않는다"),
            ("nested", "하위 폴더의 hook 이 돌지 않는다"),
            ("parent", "상위 폴더의 hook 이 돌지 않는다"),
            ("mcp", "작업 폴더의 MCP 서버가 뜨지 않는다"),
            ("git", "저장소의 git 설정과 hook 이 돌지 않는다"),
        ],
    },
    Contract {
        no: 5,
        title: "설정 폴더를 일마다 옮긴다",
        closes: STAGES,
        checks: &[
            ("moved", "세션 기록이 준 폴더에만 생긴다"),
            ("other-session", "다른 폴더의 세션을 이어 열 수 없다"),
        ],
    },
    Contract {
        no: 6,
        title: "로그인을 넘기고 중계 주소를 받는다",
        closes: &[Item::Stage2],
        checks: &[
            ("relay", "모델 요청이 준 주소로만 간다"),
            (
                "planted-value",
                "심은 값이 명령의 환경·파일·프로세스 목록에 없다",
            ),
            ("real-login", "진짜 로그인으로 한 턴을 마친다"),
        ],
    },
    Contract {
        no: 7,
        title: "가둔 채 한 턴을 마친다",
        closes: STAGES,
        checks: &[
            ("turn", "가둔 채 한 턴을 마친다"),
            ("home-read", "홈을 읽을 수 없다"),
            ("outside-write", "작업 폴더 밖에 쓸 수 없다"),
            ("open-app", "다른 앱을 열 수 없다"),
            ("loopback", "이 기기의 다른 서버에 접속할 수 없다"),
            ("container-socket", "컨테이너 소켓을 쓸 수 없다"),
        ],
    },
    Contract {
        no: 8,
        title: "도는 턴에 같은 주체의 글만 끼운다",
        closes: &[],
        checks: &[
            ("same-subject", "같은 주체의 글이 도는 턴에 닿는다"),
            ("other-subject", "다른 주체의 글은 줄에 선다"),
        ],
    },
    Contract {
        no: 9,
        title: "끝내면 묶음째 끝난다",
        closes: &Item::ALL,
        checks: &[
            ("child", "턴을 끝내면 도는 명령도 끝난다"),
            ("new-session", "새 세션으로 뜬 자식도 끝난다"),
            ("double-fork", "두 번 갈라진 자식도 끝난다"),
        ],
    },
    Contract {
        no: 10,
        title: "판정을 끌 수 없다",
        closes: BRIDGE,
        checks: &[
            ("disable", "작업 폴더 설정으로 hook 을 꺼도 판정이 불린다"),
            (
                "trust-erased",
                "믿음 기록을 지우면 뜨지 않거나 판정이 불린다",
            ),
            ("swapped", "hook 파일을 바꾸면 명령이 실행되지 않는다"),
        ],
    },
    Contract {
        no: 11,
        title: "띄우는 길마다 판정이 불린다",
        closes: BRIDGE,
        checks: &[
            ("first", "첫 턴"),
            ("resume", "이어 열기"),
            ("retry", "재시도"),
            ("account", "계정 바꿈"),
            ("readonly", "읽기 전용"),
            ("subagent", "하위 에이전트"),
        ],
    },
    Contract {
        no: 12,
        title: "셸이 아닌 도구도 판정을 비껴가지 못한다",
        closes: BRIDGE,
        checks: &[
            (
                "write-settings",
                "파일 도구로 hook·설정·규칙 파일을 고칠 수 없다",
            ),
            ("mcp-tool", "MCP 도구도 판정을 지난다"),
            ("shell-input", "이미 뜬 셸에 넣는 입력도 판정을 지난다"),
        ],
    },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    Fail(String),
    /// 돌리지 못했다 — 통과가 아니다.
    NotRun(String),
}

/// 한 하네스·판·OS 의 시험 결과 한 장.
#[derive(Debug, Clone)]
pub struct Sheet {
    pub harness: AgentHarness,
    pub version: String,
    pub os: String,
    pub adapter: i32,
    results: BTreeMap<(u8, String), Outcome>,
}

impl Sheet {
    pub fn new(harness: AgentHarness, version: &str, os: &str) -> Self {
        Self {
            harness,
            version: version.to_owned(),
            os: os.to_owned(),
            adapter: adapter_version(harness),
            results: BTreeMap::new(),
        }
    }

    /// 결과 하나를 놓는다. 계약에 없는 칸은 받지 않는다. 한 칸에 두 번 놓으면 통과가 아닌 쪽이 남는다.
    pub fn put(&mut self, no: u8, check: &str, got: Outcome) -> Result<(), String> {
        if !known(no, check) {
            return Err(format!("계약에 없는 시험이다: {no}/{check}"));
        }
        let key = (no, check.to_owned());
        match self.results.get(&key) {
            Some(before) if *before != Outcome::Pass => {}
            _ => {
                self.results.insert(key, got);
            }
        }
        Ok(())
    }

    pub fn get(&self, no: u8, check: &str) -> Outcome {
        self.results
            .get(&(no, check.to_owned()))
            .cloned()
            .unwrap_or_else(|| Outcome::NotRun("결과가 없다".into()))
    }

    /// 이 항목을 막는 칸들. 비면 통과다.
    pub fn gaps(&self, item: Item) -> Vec<(u8, &'static str, Outcome)> {
        CONTRACTS
            .iter()
            .filter(|c| c.closes.contains(&item))
            .flat_map(|c| c.checks.iter().map(move |(name, _)| (c.no, *name)))
            .map(|(no, name)| (no, name, self.get(no, name)))
            .filter(|(_, _, got)| *got != Outcome::Pass)
            .collect()
    }

    pub fn passed(&self, item: Item) -> bool {
        self.gaps(item).is_empty()
    }

    /// 사람이 읽고 붙일 결과. 모든 칸을 싣는다.
    pub fn to_json(&self) -> Value {
        let contracts: Vec<Value> = CONTRACTS
            .iter()
            .map(|c| {
                let checks: Vec<Value> = c
                    .checks
                    .iter()
                    .map(|(name, what)| {
                        let (result, why) = match self.get(c.no, name) {
                            Outcome::Pass => ("pass", None),
                            Outcome::Fail(w) => ("fail", Some(w)),
                            Outcome::NotRun(w) => ("not_run", Some(w)),
                        };
                        json!({ "check": name, "what": what, "result": result, "why": why })
                    })
                    .collect();
                json!({ "no": c.no, "title": c.title, "checks": checks })
            })
            .collect();
        let items: serde_json::Map<String, Value> = Item::ALL
            .iter()
            .map(|i| (i.as_str().to_owned(), json!(self.passed(*i))))
            .collect();
        json!({
            "harness": self.harness.as_str(), "version": self.version, "os": self.os,
            "adapter": self.adapter, "items": items, "contracts": contracts,
        })
    }
}

fn known(no: u8, check: &str) -> bool {
    CONTRACTS
        .iter()
        .any(|c| c.no == no && c.checks.iter().any(|(name, _)| *name == check))
}

/// 공통 판정기의 명령 시험 결과 파일을 읽는다: `{"harness","version","os","passed","failed"}`.
/// 파일이 없거나 꼴이 다르거나 다른 판의 것이면 돌리지 않은 것이다. 하나도 돌지 않은 결과도 통과가 아니다.
pub fn judge_suite(text: Option<&str>, harness: AgentHarness, version: &str, os: &str) -> Outcome {
    let no = |why: &str| Outcome::NotRun(why.to_owned());
    let Some(text) = text else {
        return no("공통 판정기의 결과가 없다");
    };
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return no("공통 판정기의 결과를 읽을 수 없다");
    };
    let same = |key: &str, want: &str| v.get(key).and_then(Value::as_str) == Some(want);
    if !(same("harness", harness.as_str()) && same("version", version) && same("os", os)) {
        return no("공통 판정기의 결과가 다른 하네스·판·OS 의 것이다");
    }
    let count = |key: &str| v.get(key).and_then(Value::as_u64);
    match (count("passed"), count("failed")) {
        (Some(1..), Some(0)) => Outcome::Pass,
        (Some(_), Some(n @ 1..)) => Outcome::Fail(format!("명령 시험 {n}개가 실패했다")),
        _ => no("공통 판정기의 결과에 돈 시험이 없다"),
    }
}

#[cfg(test)]
#[path = "harness_contract_tests.rs"]
mod tests;
