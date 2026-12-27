use super::*;

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tmp(tag: &str) -> Tmp {
    let p = std::env::temp_dir().join(format!(
        "hk-poollogin-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    Tmp(p)
}

/// 계정 폴더 `<t>/accounts/team/a1` 과 그 안 로그인 파일(정규 파일).
fn account(t: &Tmp, files: &[&str]) -> PathBuf {
    let dir = t.0.join("accounts/team/a1");
    fs::create_dir_all(&dir).unwrap();
    for f in files {
        let p = dir.join(f);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "{\"fake\":1}").unwrap();
    }
    dir
}

/// 정규 파일 원본·원본 없음(로그인 전)은 통과한다.
#[test]
fn regular_or_missing_login_files_pass() {
    let t = tmp("ok");
    let dir = account(&t, &["auth.json", "opencode/auth.json"]);
    verify_pool_login(
        &dir,
        "team",
        "a1",
        &[
            "auth.json",
            "models.json",
            "opencode/auth.json",
            "kilo/auth.json",
        ],
    )
    .unwrap();
}

/// 경로가 `<뿌리>/<풀>/<계정>` 꼴이 아니면(이름 칸이 다르면) 거절한다.
#[test]
fn path_must_be_root_pool_account() {
    let t = tmp("names");
    let dir = account(&t, &["auth.json"]);
    assert_eq!(
        verify_pool_login(&dir, "team", "a2", &["auth.json"]),
        Err(PoolLoginError::NotAccountPath)
    );
    assert_eq!(
        verify_pool_login(&dir, "other", "a1", &["auth.json"]),
        Err(PoolLoginError::NotAccountPath)
    );
    // 계정 폴더가 없으면 진짜 폴더가 아니다.
    assert_eq!(
        verify_pool_login(&t.0.join("accounts/team/a9"), "team", "a9", &["auth.json"]),
        Err(PoolLoginError::AccountDirNotReal)
    );
    // 로그인 파일 자리에 폴더가 있으면 정규 파일이 아니다.
    fs::create_dir_all(dir.join("models.json")).unwrap();
    assert_eq!(
        verify_pool_login(&dir, "team", "a1", &["models.json"]),
        Err(PoolLoginError::LoginNotFile)
    );
}

#[cfg(unix)]
mod links {
    use super::*;
    use std::os::unix::fs::symlink;

    /// security k1 시험 — 원본 로그인 파일을 **사람 auth.json 링크**로 심으면 거절한다(풀 턴이 사람 자격으로 돌지 않게).
    #[test]
    fn login_file_linked_to_person_auth_is_rejected() {
        let t = tmp("link");
        let person = t.0.join("person/.pi/agent/auth.json");
        fs::create_dir_all(person.parent().unwrap()).unwrap();
        fs::write(&person, "{\"person\":1}").unwrap();
        let dir = account(&t, &[]);
        symlink(&person, dir.join("auth.json")).unwrap();
        assert_eq!(
            verify_pool_login(&dir, "team", "a1", &["auth.json", "models.json"]),
            Err(PoolLoginError::LoginIsLink)
        );
        // 끊긴 링크도 링크다.
        fs::remove_file(&person).unwrap();
        assert_eq!(
            verify_pool_login(&dir, "team", "a1", &["auth.json"]),
            Err(PoolLoginError::LoginIsLink)
        );
    }

    /// 원본까지 가는 중간 폴더(opencode `opencode/`)가 사람 data 폴더 링크여도 거절한다.
    #[test]
    fn intermediate_dir_link_is_rejected() {
        let t = tmp("mid");
        let person = t.0.join("person/.local/share/opencode");
        fs::create_dir_all(&person).unwrap();
        fs::write(person.join("auth.json"), "{\"person\":1}").unwrap();
        let dir = account(&t, &[]);
        symlink(&person, dir.join("opencode")).unwrap();
        assert_eq!(
            verify_pool_login(&dir, "team", "a1", &["opencode/auth.json"]),
            Err(PoolLoginError::LoginIsLink)
        );
    }

    /// 계정 폴더·풀 폴더 자체가 링크면(뿌리 밖으로 나간다) 거절한다.
    #[test]
    fn account_or_pool_dir_link_is_rejected() {
        let t = tmp("dirlink");
        let person = t.0.join("person/.pi/agent");
        fs::create_dir_all(&person).unwrap();
        fs::write(person.join("auth.json"), "{\"person\":1}").unwrap();
        fs::create_dir_all(t.0.join("accounts/team")).unwrap();
        symlink(&person, t.0.join("accounts/team/a1")).unwrap();
        assert_eq!(
            verify_pool_login(&t.0.join("accounts/team/a1"), "team", "a1", &["auth.json"]),
            Err(PoolLoginError::AccountDirNotReal)
        );
        // 풀 폴더가 링크.
        let elsewhere = t.0.join("elsewhere");
        fs::create_dir_all(elsewhere.join("a1")).unwrap();
        symlink(&elsewhere, t.0.join("accounts/pool2")).unwrap();
        assert_eq!(
            verify_pool_login(
                &t.0.join("accounts/pool2/a1"),
                "pool2",
                "a1",
                &["auth.json"]
            ),
            Err(PoolLoginError::AccountDirNotReal)
        );
    }

    /// 뿌리 자체(사람이 env 로 옮긴 자리)는 링크여도 된다 — 그 아래가 진짜 `<풀>/<계정>` 이면 통과.
    #[test]
    fn linked_root_is_allowed() {
        let t = tmp("rootlink");
        let real = t.0.join("real-root");
        fs::create_dir_all(real.join("team/a1")).unwrap();
        fs::write(real.join("team/a1/auth.json"), "{}").unwrap();
        symlink(&real, t.0.join("root")).unwrap();
        verify_pool_login(&t.0.join("root/team/a1"), "team", "a1", &["auth.json"]).unwrap();
    }
}

/// H11c-2 C k2-pi — pi 1.4.0 실측으로 풀리는 꼴(`$VAR`·`${VAR}`·`!명령`)이 `apiKey`·`headers` 에 있으면 거절, 리터럴은 통과.
#[test]
fn models_json_keys_must_be_literal() {
    let t = tmp("models");
    let f = t.0.join("models.json");
    let check = |body: &str| {
        fs::write(&f, body).unwrap();
        verify_models_json_literal(&f)
    };
    let ok = r#"{"providers":{"p":{"baseUrl":"https://x.example/v1","apiKey":"sk-lit","headers":{"X-A":"v"},
        "models":[{"id":"m$1"}]}}}"#;
    assert_eq!(check(ok), Ok(()), "모델 id 의 $ 는 키 칸이 아니다");
    for bad in [
        r#"{"providers":{"p":{"apiKey":"$PERSON_KEY"}}}"#,
        r#"{"providers":{"p":{"apiKey":"${PERSON_KEY}"}}}"#,
        r#"{"providers":{"p":{"apiKey":"!cat ~/.secret"}}}"#,
        r#"{"providers":{"p":{"apiKey":"lit","headers":{"Authorization":"!echo Bearer x"}}}}"#,
        r#"{"providers":{"p":{"headers":{"Authorization":"Bearer ${PERSON_KEY}"}}}}"#,
        "not json",
    ] {
        assert_eq!(
            check(bad),
            Err(PoolLoginError::ModelsKeyNotLiteral),
            "{bad}"
        );
    }
    fs::remove_file(&f).unwrap();
    assert_eq!(verify_models_json_literal(&f), Ok(()), "없으면 통과");
}

/// H11c-2 C k2-pi(security s155 막음 1) — pi 1.4.0 은 `auth.json` 의 `type:"api_key"` 자격 `key` 도 `$VAR`·`${VAR}`·`!명령` 으로 푼다.
/// 그런 key 는 거절, 리터럴 key·OAuth 자격(같은 꼴 글자가 있어도 풀지 않는다)은 통과.
#[test]
fn auth_json_api_keys_must_be_literal() {
    let t = tmp("authlit");
    let f = t.0.join("auth.json");
    let check = |body: &str| {
        fs::write(&f, body).unwrap();
        verify_auth_json_literal(&f)
    };
    let ok = r#"{"a":{"type":"api_key","key":"sk-lit","env":{"X":"$Y"}},
        "o":{"type":"oauth","access":"$A","refresh":"!r","expires":1},
        "n":{"type":"api_key"}}"#;
    assert_eq!(check(ok), Ok(()), "리터럴 key·OAuth·key 없음은 통과");
    for bad in [
        r#"{"a":{"type":"api_key","key":"$X"}}"#,
        r#"{"a":{"type":"api_key","key":"${X}"}}"#,
        r#"{"a":{"type":"api_key","key":"!echo sk-x"}}"#,
        r#"{"o":{"type":"oauth","access":"a","refresh":"r","expires":1},"a":{"type":"api_key","key":"pre$X"}}"#,
        "[]",
        "not json",
    ] {
        assert_eq!(check(bad), Err(PoolLoginError::AuthKeyNotLiteral), "{bad}");
    }
    fs::remove_file(&f).unwrap();
    assert_eq!(verify_auth_json_literal(&f), Ok(()), "없으면 통과");
    // 한 번에 보는 함수(omp D 도 쓴다)는 models.json 도 본다.
    fs::write(&f, r#"{"a":{"type":"api_key","key":"sk-lit"}}"#).unwrap();
    fs::write(
        t.0.join("models.json"),
        r#"{"providers":{"p":{"apiKey":"$K"}}}"#,
    )
    .unwrap();
    assert_eq!(
        verify_pi_login_literal(&t.0),
        Err(PoolLoginError::ModelsKeyNotLiteral)
    );
    fs::write(t.0.join("models.json"), "{}").unwrap();
    assert_eq!(verify_pi_login_literal(&t.0), Ok(()));
    fs::write(&f, r#"{"a":{"type":"api_key","key":"!cat ~/.k"}}"#).unwrap();
    assert_eq!(
        verify_pi_login_literal(&t.0),
        Err(PoolLoginError::AuthKeyNotLiteral)
    );
}
