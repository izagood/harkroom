//! 되돌리기 어려운 것의 표 — 정본은 옆의 `hard_to_undo.json` 하나다. 지금은 [`super::command_look`] 이 기기에 보내 **적기만** 한다.
//!
//! - 표는 서버 바이너리에 들어 있다. 바꾸는 라우트도 도구도 DB 칸도 없다 — 에이전트가 턴에서 바꿀 길이 없고, 고치려면 PR 과 판올림이 필요하다.
//! - 읽는 법과 판정은 [`harkroom_proto::hard_to_undo`] 다(기기 쪽도 같은 것을 쓴다). 표를 읽지 못하면 그 판정이 모든 명령에 묻는다.
//! - `"ask": null` 인 줄은 소유자가 아직 정하지 않은 것이다. 정할 때까지 묻고, 정해지면 그 값만 바꾼다.
use harkroom_proto::hard_to_undo::{Scene, Table, Verdict};
use std::sync::OnceLock;

/// 표의 글자 그대로 — 기기에 보낼 때도 이것을 보낸다.
pub const TABLE_JSON: &str = include_str!("hard_to_undo.json");

/// 읽은 표. 이상하면 `None` 이고 로그를 한 번 남긴다.
pub fn table() -> Option<&'static Table> {
    static T: OnceLock<Option<Table>> = OnceLock::new();
    T.get_or_init(|| {
        Table::parse(TABLE_JSON)
            .inspect_err(|e| {
                eprintln!("hard to undo: table unreadable, asking for everything: {e}")
            })
            .ok()
    })
    .as_ref()
}

/// 서버의 표로 명령 한 줄을 판정한다.
pub fn judge(line: &str, scene: &Scene) -> Verdict {
    harkroom_proto::hard_to_undo::judge(table(), line, scene)
}

#[cfg(test)]
mod tests {
    use super::*;
    use harkroom_proto::hard_to_undo::{Answer, Repo};

    #[test]
    fn the_shipped_table_is_readable_and_judges() {
        assert!(table().is_some());
        let scene = Scene {
            cwd: None,
            made: &[],
            trial: &[],
            facts: &[],
            repo: &|_| Repo::Unknown,
            resolve: &|_| None,
            root: &|_| None,
        };
        assert_eq!(judge("rm -rf /srv/x", &scene).answer, Answer::Ask);
        assert_eq!(judge("ls -la", &scene).answer, Answer::Clear);
    }
}
