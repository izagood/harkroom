//! 외부 실행 에이전트의 웹훅 주소와 키를 봉인하고 여는 상자. 비밀 보관소와 같은 키 묶음을 쓰되 봉투가 다르고, 봉투는 봇·용도·판에
//! 묶인다([`ExternalAad`]). 여는 데 실패한 까닭은 밖에 알리지 않는다.
use crate::secrets::keyring::{ExternalAad, LoadedSecretKeys, SecretKeyring};
use sqlx::PgPool;
use std::fmt;
use zeroize::Zeroizing;

const URL: &str = "webhook_url";
const KEY: &str = "webhook_key";

pub struct WebhookBox(SecretKeyring);

impl fmt::Debug for WebhookBox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WebhookBox(<redacted>)")
    }
}

/// 봉인한 주소와 키.
pub struct Sealed {
    pub url: String,
    pub key: String,
}

/// 연 주소와 키. 로그에 찍히지 않는다.
pub struct Opened {
    pub url: Zeroizing<String>,
    pub key: Zeroizing<String>,
}

impl fmt::Debug for Opened {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Opened(<redacted>)")
    }
}

impl WebhookBox {
    /// 기동 한 번. 보관소가 꺼졌거나 키가 확인값과 맞지 않으면 `Ok(None)`.
    pub async fn from_env(pool: &PgPool) -> Result<Option<Self>, String> {
        let v = crate::secrets::verify::load_verified_from_env(pool).await?;
        Ok(v.and_then(|v| v.keyring).map(Self))
    }

    /// 키 폴더에서 바로 연다(시험).
    #[doc(hidden)]
    pub fn load(dir: &str, active: &str) -> Option<Self> {
        let l: LoadedSecretKeys =
            crate::secrets::keyring::load_secret_keys(Some(dir), Some(active)).ok()??;
        SecretKeyring::new(l).ok().map(Self)
    }

    pub fn seal(&self, agent: &str, version: i32, url: &str, key: &str) -> Sealed {
        let aad = |purpose| ExternalAad {
            purpose,
            agent_id: agent,
            version,
        };
        Sealed {
            url: self.0.seal_external(url.as_bytes(), &aad(URL)),
            key: self.0.seal_external(key.as_bytes(), &aad(KEY)),
        }
    }

    pub fn open(&self, agent: &str, version: i32, s: &Sealed) -> Option<Opened> {
        let get = |purpose, v: &str| {
            let b = self.0.open_external(
                v,
                &ExternalAad {
                    purpose,
                    agent_id: agent,
                    version,
                },
            )?;
            std::str::from_utf8(b.as_bytes())
                .ok()
                .map(|s| Zeroizing::new(s.to_owned()))
        };
        Some(Opened {
            url: get(URL, &s.url)?,
            key: get(KEY, &s.key)?,
        })
    }
}
