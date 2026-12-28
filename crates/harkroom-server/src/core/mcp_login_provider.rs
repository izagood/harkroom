//! 서버가 로그인을 맡는 MCP 공급자 표. 주소는 이 표에서만 나온다 — 화면·기기·응답이 준 주소로는 토큰을 보내지 않는다.
//!
//! 값은 공급자가 공개한 메타데이터(`/.well-known/oauth-protected-resource`·`oauth-authorization-server`)에서 옮겼다(2026-12-28).
//! 바뀌면 로그인이 실패하고, 이 표를 고치는 PR 로만 바꾼다. 부르는 쪽은 리다이렉트를 따라가지 않는다.
use url::Url;

/// 호출용 토큰을 취소하는 방식.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revoke {
    /// 취소할 토큰 자신을 Bearer 로 싣는다(slack `auth.revoke`).
    Bearer(&'static str),
    /// RFC 7009 — 토큰을 폼으로 싣는다.
    Form(&'static str),
}

impl Revoke {
    pub fn url(self) -> &'static str {
        match self {
            Self::Bearer(u) | Self::Form(u) => u,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provider {
    /// DB `provider` 칸이자 MCP 이름.
    pub key: &'static str,
    /// 턴이 직접 부르는 MCP 주소이자 로그인 때의 `resource`.
    pub mcp_url: &'static str,
    pub authorize_url: &'static str,
    pub token_url: &'static str,
    /// 서버가 스스로 클라이언트를 등록하는 주소. 없으면 정해진 클라이언트 id 를 쓴다.
    pub register_url: Option<&'static str>,
    pub revoke: Revoke,
    /// 로그인 때 청하는 범위 — 기기 로그인이 메타데이터에서 읽어 쓰는 것과 같다. 넓히지 않는다.
    pub scope: &'static str,
    /// 위 주소들의 호스트 전부 — 전체 일치로만 본다.
    pub hosts: &'static [&'static str],
}

pub const SLACK: Provider = Provider {
    key: "slack",
    mcp_url: "https://mcp.slack.com/mcp",
    authorize_url: "https://slack.com/oauth/v2_user/authorize",
    token_url: "https://slack.com/api/oauth.v2.user.access",
    register_url: None,
    revoke: Revoke::Bearer("https://slack.com/api/auth.revoke"),
    scope: "canvases:read canvases:write channels:history channels:read channels:write chat:write \
            emoji:read files:read files:write groups:history groups:read groups:write im:history \
            im:read im:write lists:read lists:write mpim:history mpim:read mpim:write pins:read \
            pins:write reactions:read reactions:write search:read.files search:read.im \
            search:read.mpim search:read.private search:read.public search:read.users todos:read \
            todos:write users:read users:read.email",
    hosts: &["mcp.slack.com", "slack.com"],
};

pub const JIRA: Provider = Provider {
    key: "jira",
    mcp_url: "https://mcp.atlassian.com/v2/mcp",
    authorize_url: "https://auth.atlassian.com/authorize",
    token_url: "https://auth.atlassian.com/oauth/token",
    register_url: Some("https://auth.atlassian.com/VCeDsk8ZHncYF1g234fKtc4lNipbBhu3/dcr/register"),
    revoke: Revoke::Form("https://auth.atlassian.com/oauth/revoke"),
    scope: "read:me read:account offline_access email read:jira:agent-interface \
            write:jira:agent-interface search:jira:agent-interface delete:jira:agent-interface \
            manage:jira:agent-interface read:confluence:agent-interface \
            write:confluence:agent-interface search:confluence:agent-interface \
            search:rovo:agent-interface search:code:agent-interface read:jsm:agent-interface \
            write:jsm:agent-interface read:all:twg write:all:twg read:goals:agent-interface \
            write:goals:agent-interface read:projects:agent-interface \
            write:projects:agent-interface read:bitbucket:agent-interface \
            write:bitbucket:agent-interface read:loom:agent-interface write:loom:agent-interface \
            read:talent:agent-interface write:talent:agent-interface \
            read:jira-align:agent-interface write:jira-align:agent-interface \
            read:teams:agent-interface write:teams:agent-interface read:artifacts:agent-interface \
            write:artifacts:agent-interface read:capacity-planning:agent-interface \
            write:capacity-planning:agent-interface read:focus:agent-interface \
            write:focus:agent-interface read:assets:agent-interface write:assets:agent-interface \
            read:trello:agent-interface write:trello:agent-interface",
    hosts: &["mcp.atlassian.com", "auth.atlassian.com"],
};

pub const PROVIDERS: &[Provider] = &[SLACK, JIRA];

pub fn find(key: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.key == key)
}

impl Provider {
    /// 이 공급자의 주소로 받아들일 수 있는가 — https·443·호스트 전체 일치·사용자 정보와 조각 없음. 아니면 `None`.
    pub fn accept(&self, raw: &str) -> Option<Url> {
        let u = Url::parse(raw).ok()?;
        let ok = u.scheme() == "https"
            && u.port().is_none()
            && u.username().is_empty()
            && u.password().is_none()
            && u.fragment().is_none()
            && u.host_str().is_some_and(|h| self.hosts.contains(&h));
        ok.then_some(u)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_address_in_the_table_passes_its_own_check() {
        for p in PROVIDERS {
            for u in [p.mcp_url, p.authorize_url, p.token_url, p.revoke.url()]
                .into_iter()
                .chain(p.register_url)
            {
                assert!(p.accept(u).is_some(), "{} {u}", p.key);
            }
            assert_eq!(find(p.key), Some(p));
        }
        assert!(find("rcms").is_none());
    }

    #[test]
    fn anything_but_the_exact_host_over_https_443_is_refused() {
        for u in [
            "http://slack.com/api/x",
            "https://slack.com:8443/api/x",
            "https://evil-slack.com/api/x",
            "https://slack.com.example.com/api/x",
            "https://api.slack.com/api/x",
            "https://slack.com@example.com/api/x",
            "https://u:p@slack.com/api/x",
            "https://slack.com./api/x",
            "https://slack.com/api/x#f",
            "https://auth.atlassian.com/oauth/token",
            "slack.com/api/x",
            "",
        ] {
            assert!(SLACK.accept(u).is_none(), "{u}");
        }
        // 443 을 적은 꼴은 기본 포트라 같은 주소다.
        assert!(SLACK.accept("https://slack.com:443/api/x").is_some());
    }
}
