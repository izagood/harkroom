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
    hosts: &["mcp.slack.com", "slack.com"],
};

pub const JIRA: Provider = Provider {
    key: "jira",
    mcp_url: "https://mcp.atlassian.com/v2/mcp",
    authorize_url: "https://auth.atlassian.com/authorize",
    token_url: "https://auth.atlassian.com/oauth/token",
    register_url: Some("https://auth.atlassian.com/VCeDsk8ZHncYF1g234fKtc4lNipbBhu3/dcr/register"),
    revoke: Revoke::Form("https://auth.atlassian.com/oauth/revoke"),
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
