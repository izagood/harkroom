//! OS 난수. 유닉스는 `/dev/urandom`, Windows 는 `BCryptGenRandom`(시스템 기본 RNG)이다.
//!
//! 업무 코드는 `/dev/urandom` 을 직접 열지 않고 이것을 부른다 — Windows 에는 그 파일이 없다.
//! 실패하면 `Err` 를 돌려준다. 난수를 못 얻었을 때 0 이나 시각으로 채워 넘기지 않는다(부르는 쪽이 정한다).

use std::io;

/// `buf` 를 OS 난수로 채운다.
#[cfg(unix)]
pub fn fill(buf: &mut [u8]) -> io::Result<()> {
    use std::io::Read;
    std::fs::File::open("/dev/urandom")?.read_exact(buf)
}

/// `buf` 를 OS 난수로 채운다.
#[cfg(windows)]
pub fn fill(buf: &mut [u8]) -> io::Result<()> {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    // cbBuffer 가 u32 라 큰 버퍼는 나눠 채운다.
    for chunk in buf.chunks_mut(u32::MAX as usize) {
        // SAFETY: 알고리즘 핸들은 SYSTEM_PREFERRED_RNG 일 때 null 이어야 한다.
        // 포인터·길이는 살아 있는 `chunk` 의 것이다.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                chunk.as_mut_ptr(),
                chunk.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status < 0 {
            return Err(io::Error::other(format!(
                "BCryptGenRandom 실패(NTSTATUS {status:#010x})"
            )));
        }
    }
    Ok(())
}

/// OS 난수 `n` 바이트를 소문자 16진수로.
pub fn hex(n: usize) -> io::Result<String> {
    let mut b = vec![0u8; n];
    fill(&mut b)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_and_differs() {
        let mut a = [0u8; 32];
        let mut b = [0u8; 32];
        fill(&mut a).unwrap();
        fill(&mut b).unwrap();
        assert_ne!(a, [0u8; 32]);
        assert_ne!(a, b);
    }

    #[test]
    fn empty_buffer_ok() {
        fill(&mut []).unwrap();
    }

    #[test]
    fn hex_len_and_charset() {
        let h = hex(16).unwrap();
        assert_eq!(h.len(), 32);
        assert!(
            h.bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
    }
}
