//! 계정 이름(팀 이름·메일)의 봉투 — 표에는 암호문만 둔다(칸 `provider_usage.label_sealed`, migration 341).
//!
//! - 키: `HARKROOM_MACHINE_ID_KEY` 에서 HKDF-SHA256 으로 이 용도의 키를 따로 만든다. 받은 키를 그대로 쓰지 않는다.
//! - 꼴: 판 번호 1바이트 + 난수 12바이트 + 암호문 + 인증표 16바이트(AES-256-GCM).
//! - 풀·기기·계정 자리를 함께 묶는다(AAD) — 다른 줄로 옮긴 암호문은 열리지 않는다.
//! - 실패는 모두 `None` 이다. 봉하지 못하면 이름 없이 적고, 열지 못하면 빈 이름으로 본다. 평문으로 대신하지 않는다.
use aes_gcm::aead::{AeadInOut, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use hkdf::Hkdf;
use sha2_011::Sha256;
use zeroize::Zeroizing;

const VERSION: u8 = 1;
const IV_LEN: usize = 12;
const TAG_LEN: usize = 16;
const KEY_INFO: &[u8] = b"harkroom provider usage label key v1";

/// 이름을 묶어 두는 자리 — 표의 기본 키 그대로.
#[derive(Clone, Copy)]
pub struct Place<'a> {
    credential_id: &'a str,
    operator_id: &'a str,
    account_ref: &'a str,
}

impl<'a> Place<'a> {
    pub fn new(credential_id: &'a str, operator_id: &'a str, account_ref: &'a str) -> Self {
        Self {
            credential_id,
            operator_id,
            account_ref,
        }
    }
    /// uuid 의 대소문자는 같은 줄이라 맞춘다. 칸 안에 NUL 이 올 수 없어 경계가 섞이지 않는다.
    fn aad(&self) -> Vec<u8> {
        format!(
            "harkroom provider usage label v1\0{}\0{}\0{}",
            self.credential_id.to_ascii_lowercase(),
            self.operator_id.to_ascii_lowercase(),
            self.account_ref
        )
        .into_bytes()
    }
}

fn cipher(key: &[u8; 32]) -> Option<Aes256Gcm> {
    let mut k = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, key)
        .expand(KEY_INFO, &mut k[..])
        .ok()?;
    Aes256Gcm::new_from_slice(&k[..]).ok()
}

pub fn seal(key: &[u8; 32], place: Place<'_>, name: &str) -> Option<Vec<u8>> {
    let mut iv = [0u8; IV_LEN];
    getrandom::fill(&mut iv).ok()?;
    let mut out = Vec::with_capacity(1 + IV_LEN + name.len() + TAG_LEN);
    out.push(VERSION);
    out.extend_from_slice(&iv);
    let mut buf = Zeroizing::new(name.as_bytes().to_vec());
    let tag = cipher(key)?
        .encrypt_inout_detached(
            &Nonce::try_from(&iv[..]).ok()?,
            &place.aad(),
            buf.as_mut_slice().into(),
        )
        .ok()?;
    out.extend_from_slice(&buf);
    out.extend_from_slice(tag.as_slice());
    Some(out)
}

pub fn open(key: &[u8; 32], place: Place<'_>, sealed: &[u8]) -> Option<String> {
    let (version, rest) = sealed.split_first()?;
    if *version != VERSION || rest.len() <= IV_LEN + TAG_LEN {
        return None;
    }
    let (iv, rest) = rest.split_at(IV_LEN);
    let (body, tag) = rest.split_at(rest.len() - TAG_LEN);
    let mut buf = body.to_vec();
    cipher(key)?
        .decrypt_inout_detached(
            &Nonce::try_from(iv).ok()?,
            &place.aad(),
            buf.as_mut_slice().into(),
            &Tag::try_from(tag).ok()?,
        )
        .ok()?;
    String::from_utf8(buf).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [7; 32];
    const HERE: Place<'static> = Place {
        credential_id: "0a000000-0000-4000-8000-000000000001",
        operator_id: "0b000000-0000-4000-8000-000000000002",
        account_ref: "a1",
    };

    #[test]
    fn opens_only_in_its_own_place_with_its_own_key() {
        let s = seal(&KEY, HERE, "Org-Lime 팀").unwrap();
        assert_eq!(open(&KEY, HERE, &s).as_deref(), Some("Org-Lime 팀"));
        let upper = HERE.credential_id.to_uppercase();
        let same = Place {
            credential_id: &upper,
            ..HERE
        };
        assert!(open(&KEY, same, &s).is_some());
        for other in [
            Place {
                credential_id: HERE.operator_id,
                ..HERE
            },
            Place {
                operator_id: HERE.credential_id,
                ..HERE
            },
            Place {
                account_ref: "a2",
                ..HERE
            },
        ] {
            assert_eq!(open(&KEY, other, &s), None);
        }
        assert_eq!(open(&[8; 32], HERE, &s), None);
        // 받은 키를 그대로 쓰지 않는다.
        let raw = Aes256Gcm::new_from_slice(&KEY).unwrap();
        let (iv, rest) = s[1..].split_at(IV_LEN);
        let (body, tag) = rest.split_at(rest.len() - TAG_LEN);
        let mut buf = body.to_vec();
        assert!(
            raw.decrypt_inout_detached(
                &Nonce::try_from(iv).unwrap(),
                &HERE.aad(),
                buf.as_mut_slice().into(),
                &Tag::try_from(tag).unwrap(),
            )
            .is_err()
        );
    }

    #[test]
    fn each_seal_differs_and_broken_values_do_not_open() {
        let s = seal(&KEY, HERE, "Org-Lime").unwrap();
        assert_ne!(s, seal(&KEY, HERE, "Org-Lime").unwrap());
        for i in 0..s.len() {
            let mut b = s.clone();
            b[i] ^= 1;
            assert_eq!(open(&KEY, HERE, &b), None, "{i}");
            assert_eq!(open(&KEY, HERE, &s[..i]), None, "{i}");
        }
    }

    #[test]
    fn the_longest_name_fits_the_column() {
        let name = "\u{1F600}".repeat(super::super::MAX_LABEL_CHARS);
        assert_eq!(seal(&KEY, HERE, &name).unwrap().len(), 509);
        assert_eq!(seal(&KEY, HERE, "a").unwrap().len(), 30);
    }
}
