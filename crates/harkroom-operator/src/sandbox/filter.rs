//! 상자 안 프로세스의 시스템 콜 거르기(seccomp BPF). `bwrap --seccomp` 에 넘길 바이트를 만든다.
//!
//! 이름공간만으로 안 닫히는 것을 막는다:
//! - **유닉스 소켓**: 작업 폴더에 놓인 소켓 파일은 네트워크 이름공간과 상관없이 연결된다. 새로 만드는 것을 막는다.
//!   짝으로 만드는 것(`socketpair`)은 연결된 채 태어나는 꼴만 둔다. 데이터그램 짝은 다른 주소로 보낼 수 있어 막는다.
//! - **`io_uring`**: 소켓 만들기를 이 거르개를 거치지 않고 할 수 있다.
//! - **커널 열쇠 묶음**: 이름공간으로 나뉘지 않아 이 사용자의 로그인 표가 보일 수 있다.

use libc::{BPF_ABS, BPF_ALU, BPF_AND, BPF_JEQ, BPF_JGE, BPF_JMP, BPF_K, BPF_LD, BPF_RET, BPF_W};

#[cfg(target_arch = "x86_64")]
const ARCH: Option<u32> = Some(0xC000_003E);
#[cfg(target_arch = "aarch64")]
const ARCH: Option<u32> = Some(0xC000_00B7);
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
const ARCH: Option<u32> = None;

const ALLOW: u32 = 0x7fff_0000;
const KILL_PROCESS: u32 = 0x8000_0000;
const fn errno(e: i32) -> u32 {
    0x0005_0000 | e as u32
}

/// `struct seccomp_data` 의 자리. 인자는 64비트의 아래 32비트만 본다 — 여기서 보는 인자는 커널도 32비트로 읽는다.
const NR: u32 = 0;
const ARCH_AT: u32 = 4;
const fn arg(n: u32) -> u32 {
    16 + n * 8
}

/// 없는 것으로 답한다 — 프로그램이 다른 길로 넘어간다.
const ABSENT: &[libc::c_long] = &[
    libc::SYS_io_uring_setup,
    libc::SYS_io_uring_enter,
    libc::SYS_io_uring_register,
];
const DENIED: &[libc::c_long] = &[
    libc::SYS_keyctl,
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_bpf,
    libc::SYS_perf_event_open,
    libc::SYS_userfaultfd,
    libc::SYS_mount,
    libc::SYS_umount2,
    libc::SYS_pivot_root,
    libc::SYS_move_mount,
    libc::SYS_open_tree,
    libc::SYS_fsopen,
    libc::SYS_setns,
    libc::SYS_unshare,
];
/// 단말에 글자를 밀어 넣는 `ioctl`.
const DENIED_IOCTLS: &[u32] = &[0x5412, 0x541C];

struct Prog(Vec<(u16, u8, u8, u32)>);

impl Prog {
    fn load(&mut self, at: u32) {
        self.0.push(((BPF_LD | BPF_W | BPF_ABS) as u16, 0, 0, at));
    }
    fn mask(&mut self, m: u32) {
        self.0.push(((BPF_ALU | BPF_AND | BPF_K) as u16, 0, 0, m));
    }
    fn ret(&mut self, v: u32) {
        self.0.push(((BPF_RET | BPF_K) as u16, 0, 0, v));
    }
    /// 같으면 `v` 로 끝낸다.
    fn eq_ret(&mut self, k: u32, v: u32) {
        self.0.push(((BPF_JMP | BPF_JEQ | BPF_K) as u16, 0, 1, k));
        self.ret(v);
    }
    /// 이 시스템 콜이면 `body` 를 돈다. `body` 는 모든 길이 `ret` 로 끝나야 한다.
    fn on(&mut self, nr: libc::c_long, body: impl FnOnce(&mut Prog)) {
        let mut p = Prog(Vec::new());
        body(&mut p);
        let skip = u8::try_from(p.0.len()).expect("짧은 갈래");
        self.0
            .push(((BPF_JMP | BPF_JEQ | BPF_K) as u16, 0, skip, nr as u32));
        self.0.extend(p.0);
    }
}

/// 거르개의 바이트. 이 CPU 를 모르면 `None` — 상자를 띄우지 않는다.
pub fn program() -> Option<Vec<u8>> {
    let arch = ARCH?;
    let mut p = Prog(Vec::new());
    // 다른 CPU 꼴의 번호로 부르는 길(32비트)을 닫는다.
    p.load(ARCH_AT);
    p.0.push(((BPF_JMP | BPF_JEQ | BPF_K) as u16, 1, 0, arch));
    p.ret(KILL_PROCESS);
    p.load(NR);
    if cfg!(target_arch = "x86_64") {
        // x32 꼴의 번호.
        p.0.push(((BPF_JMP | BPF_JGE | BPF_K) as u16, 0, 1, 0x4000_0000));
        p.ret(errno(libc::ENOSYS));
    }
    for nr in ABSENT {
        p.eq_ret(*nr as u32, errno(libc::ENOSYS));
    }
    for nr in DENIED {
        p.eq_ret(*nr as u32, errno(libc::EPERM));
    }
    p.on(libc::SYS_ioctl, |p| {
        p.load(arg(1));
        for c in DENIED_IOCTLS {
            p.eq_ret(*c, errno(libc::EPERM));
        }
        p.ret(ALLOW);
    });
    p.on(libc::SYS_socket, |p| {
        p.load(arg(0));
        p.eq_ret(libc::AF_INET as u32, ALLOW);
        p.eq_ret(libc::AF_INET6 as u32, ALLOW);
        // 제 네트워크의 주소 목록을 읽는 것만(NETLINK_ROUTE).
        p.0.push((
            (BPF_JMP | BPF_JEQ | BPF_K) as u16,
            0,
            3,
            libc::AF_NETLINK as u32,
        ));
        p.load(arg(2));
        p.eq_ret(libc::NETLINK_ROUTE as u32, ALLOW);
        p.ret(errno(libc::EAFNOSUPPORT));
    });
    p.on(libc::SYS_socketpair, |p| {
        p.load(arg(0));
        p.0.push((
            (BPF_JMP | BPF_JEQ | BPF_K) as u16,
            1,
            0,
            libc::AF_UNIX as u32,
        ));
        p.ret(errno(libc::EAFNOSUPPORT));
        p.load(arg(1));
        p.mask(0xf);
        p.eq_ret(libc::SOCK_STREAM as u32, ALLOW);
        p.eq_ret(libc::SOCK_SEQPACKET as u32, ALLOW);
        p.ret(errno(libc::EAFNOSUPPORT));
    });
    p.ret(ALLOW);
    // `struct sock_filter`: u16 code, u8 jt, u8 jf, u32 k.
    Some(
        p.0.into_iter()
            .flat_map(|(code, jt, jf, k)| {
                let (c, k) = (code.to_ne_bytes(), k.to_ne_bytes());
                [c[0], c[1], jt, jf, k[0], k[1], k[2], k[3]]
            })
            .collect(),
    )
}
