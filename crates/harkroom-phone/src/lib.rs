//! 폰 앱 안의 직접 연결. Dart 가 C 함수([`ffi`])로 부른다.
//!
//! - 등록·키 보관·다시 붙기·https 로 돌아가기는 Dart(`apps/mobile/lib/direct`)의 몫이다. 여기서는 **한 번 붙어 끊길 때까지**만 맡는다.
//! - 앱의 요청은 앱 폴더 안 Unix 소켓으로만 받는다. TCP 포트를 열지 않는다. 검사와 나르기는 맥과 같은 [`harkroom_direct::entry`] 다.
use harkroom_direct::entry::{Announce, Entry, Origin, run};
use harkroom_direct::{RELAYS_MAX, State, builder, dial, hold, relay_url};
use iroh::endpoint::Connection;
use iroh::{EndpointId, RelayMode, RelayUrl, SecretKey};
use serde_json::Value;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::watch;

pub mod ffi;

/// 앱의 요청에 있어야 하는 `Host`. Dart `direct_client.dart` 와 같다.
pub const HERE: &str = "localhost";
/// macOS·iOS 의 `sun_path` 는 끝 0 을 빼고 103바이트다.
const PATH_MAX: usize = 103;
const CLOSE_WAIT: Duration = Duration::from_secs(3);

/// Dart 에 알리는 것. 숫자는 `direct_native.dart` 와 같다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum Said {
    /// 새 요청을 싣지 않는다.
    Down = 0,
    /// 요청을 실어도 된다.
    Up = 1,
    /// 끝났다. 이 뒤로는 알리지 않는다.
    Ended = 2,
}

pub type Say = Arc<dyn Fn(Said) + Send + Sync>;

pub struct Want {
    key: SecretKey,
    server: EndpointId,
    relays: Vec<RelayUrl>,
    /// 커뮤니티 서버의 `host[:port]`.
    host: String,
    dir: PathBuf,
    /// 경로 첫 칸의 열쇠.
    door: String,
}

impl Want {
    /// `view` 는 `GET /auth/device-key` 의 답 그대로다. 서버가 이 키를 지금 받아 준다고 할 때만 만들어진다.
    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        let v: Value = serde_json::from_str(raw).map_err(|_| "bad_json")?;
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
        let key = secret(text("secret")).ok_or("bad_secret")?;
        let view = v.get("view").ok_or("no_view")?;
        if view.get("publicKey").and_then(Value::as_str) != Some(&key.public().to_string()) {
            return Err("not_registered");
        }
        let d = view
            .get("direct")
            .filter(|d| d.get("requests") == Some(&Value::Bool(true)))
            .ok_or("not_accepted")?;
        let server = d
            .get("serverPublicKey")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .ok_or("bad_server_key")?;
        let relays = d
            .get("relayUrls")
            .and_then(Value::as_array)
            .filter(|a| !a.is_empty())
            .ok_or("no_relay")?
            .iter()
            .take(RELAYS_MAX)
            .map(|u| relay_url(u.as_str().unwrap_or("")))
            .collect::<Result<_, _>>()
            .map_err(|_| "bad_relay")?;
        let (host, dir, door) = (text("host"), text("dir"), text("door"));
        let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| (0x21..0x7f).contains(&b));
        if !plain(host) || !Path::new(dir).is_absolute() || door.len() < 32 || !plain(door) {
            return Err("bad_place");
        }
        Ok(Self {
            key,
            server,
            relays,
            host: host.to_owned(),
            dir: dir.into(),
            door: door.to_owned(),
        })
    }
}

fn secret(hex: &str) -> Option<SecretKey> {
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    let mut b = [0u8; 32];
    for (i, o) in b.iter_mut().enumerate() {
        *o = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(SecretKey::from_bytes(&b))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// 새 기기 키. (비밀, 공개).
pub fn new_key() -> (String, String) {
    let k = SecretKey::generate();
    (hex(&k.to_bytes()), k.public().to_string())
}

/// 서버 `session_device_key::signed_message` 와 같은 글에 서명한다. 다른 글에는 서명하지 않는다.
pub fn prove(secret_hex: &str, account: &str, nonce: &str) -> Option<String> {
    let k = secret(secret_hex)?;
    if account.contains('\n') || nonce.contains('\n') {
        return None;
    }
    let text = format!(
        "harkroom-session-device-key/v1\n{account}\n{nonce}\n{}",
        k.public()
    );
    Some(hex(&k.sign(text.as_bytes()).to_bytes()))
}

/// 앱 폴더 안의 소켓 하나. 놓으면 파일을 지운다.
pub struct Place {
    file: PathBuf,
    /// 앱이 접속할 경로.
    pub reach: String,
    listener: std::os::unix::net::UnixListener,
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

impl Place {
    /// 폴더는 0700, 소켓은 0600. 앞서 남은 소켓은 지운다. 절대 경로가 길면(시뮬레이터) 그 폴더로 옮겨 가 짧은 상대 경로로 연다 —
    /// 앱은 상대 경로를 쓰는 곳이 없고, iOS 앱의 처음 자리는 `/` 라 지킬 것이 없다.
    pub fn open(dir: &Path) -> Result<Self, &'static str> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err("socket_dir"),
            _ => {}
        }
        let meta = std::fs::symlink_metadata(dir).map_err(|_| "socket_dir")?;
        if !meta.is_dir() {
            return Err("socket_dir");
        }
        std::fs::set_permissions(dir, PermissionsExt::from_mode(0o700))
            .map_err(|_| "socket_dir")?;
        for e in std::fs::read_dir(dir).map_err(|_| "socket_dir")?.flatten() {
            if e.file_type().is_ok_and(|t| t.is_socket()) {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let name = NEXT.fetch_add(1, Ordering::Relaxed).to_string();
        let file = dir.join(&name);
        let long = file.as_os_str().len() > PATH_MAX;
        let reach = if long {
            std::env::set_current_dir(dir).map_err(|_| "socket_dir")?;
            name
        } else {
            file.to_str().ok_or("socket_dir")?.to_owned()
        };
        let listener = std::os::unix::net::UnixListener::bind(&reach).map_err(|_| "socket_bind")?;
        let place = Self {
            file,
            reach,
            listener,
        };
        std::fs::set_permissions(&place.file, PermissionsExt::from_mode(0o600))
            .map_err(|_| "socket_mode")?;
        place
            .listener
            .set_nonblocking(true)
            .map_err(|_| "socket_mode")?;
        Ok(place)
    }
}

/// 선 연결 하나로 앱의 요청을 나른다. 직접 길이 끝나면 돌아온다.
async fn carry(
    c: &Connection,
    tx: &watch::Sender<State>,
    place: &Place,
    host: String,
    door: String,
    steady: Duration,
    say: Say,
) {
    let entry = Entry::new(tx.subscribe(), host, Origin::Absent);
    let tell: Announce = Arc::new(move |_, up| say(if up { Said::Up } else { Said::Down }));
    let Ok(l) = place
        .listener
        .try_clone()
        .and_then(tokio::net::UnixListener::from_std)
    else {
        return;
    };
    let accept = async {
        loop {
            match l.accept().await {
                Ok((s, _)) => {
                    if let Ok(s) = s.into_std() {
                        entry.serve(s, HERE, &door);
                    }
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    };
    tokio::select! {
        _ = hold(c, tx) => {}
        () = run(entry.clone(), steady, tell) => {}
        () = accept => {}
    }
}

/// 붙어서 끊기거나 `stop` 이 올 때까지. 어느 쪽이든 연결을 닫고 돌아온다.
async fn live(w: Want, place: Place, mut stop: watch::Receiver<bool>, say: Say) {
    let relays = RelayMode::custom(w.relays.iter().cloned());
    let Ok(ep) = builder(w.key, relays).bind().await else {
        return;
    };
    let (tx, _keep) = watch::channel(State::Off);
    let work = async {
        if let Ok(c) = dial(&ep, w.server, &w.relays).await {
            let steady = harkroom_direct::entry::STEADY;
            carry(&c, &tx, &place, w.host, w.door, steady, say).await;
            c.close(0u32.into(), b"done");
        }
    };
    tokio::select! {
        () = work => {}
        _ = stop.wait_for(|s| *s) => {}
    }
    // 닫기가 먼저다 — 보내던 것이 다시 나가지 않게 한 뒤에 기다리던 요청을 깨운다.
    if let State::Up(c) | State::Doubt(c) = &*tx.borrow() {
        c.close(0u32.into(), b"app left");
    }
    tx.send_replace(State::Off);
    let _ = tokio::time::timeout(CLOSE_WAIT, ep.close()).await;
}

/// 붙기 시작한다. (멈추는 손잡이, 앱이 접속할 소켓 경로). `say` 의 마지막은 늘 [`Said::Ended`] 다.
pub fn start(w: Want, say: Say) -> Result<(watch::Sender<bool>, String), &'static str> {
    let place = Place::open(&w.dir)?;
    let reach = place.reach.clone();
    let (stop, stopped) = watch::channel(false);
    std::thread::Builder::new()
        .name("direct-link".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("direct-link")
                .enable_all()
                .build();
            if let Ok(rt) = rt {
                rt.block_on(live(w, place, stopped, say.clone()));
                rt.shutdown_timeout(Duration::from_secs(1));
            }
            say(Said::Ended);
        })
        .map_err(|_| "thread")?;
    Ok((stop, reach))
}

#[cfg(test)]
mod tests;
