#!/bin/sh
# Tests for ops/install.sh that need no network and no Linux: platform refusal branches (stubbed uname /
# libc), checksum verification against a local fake tarball, install / re-install / uninstall into a temp HOME.
#   sh ops/install.test.sh
# The command stubs are written with single quotes on purpose: their $-expressions expand when the stub runs.
# shellcheck disable=SC2016
set -eu

here="$(cd "$(dirname "$0")" && pwd)"
script="$here/install.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fails=0

sha() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi; }

# run <expected exit: 0|fail> <text expected in output> <name> -- env assignments and args for install.sh
run() {
  want="$1"; text="$2"; name="$3"; shift 4
  set +e
  # The sandbox step (sudo, apt-get, AppArmor) is off here — it has its own tests below with every command stubbed.
  out="$(env HOME="$work/home" XDG_DATA_HOME= XDG_CONFIG_HOME= PATH="$work/stub:$PATH" \
    HARKROOM_SANDBOX_DEPS=off HARKROOM_INSTALL_TEST_APPARMOR_D="$work/no-apparmor" \
    HARKROOM_INSTALL_TEST_UNAME_S=Linux HARKROOM_INSTALL_TEST_UNAME_M=x86_64 HARKROOM_INSTALL_TEST_LIBC="glibc 2.39" \
    "$@" 2>&1)"
  code=$?
  set -e
  ok=1
  if [ "$want" = 0 ] && [ "$code" -ne 0 ]; then ok=0; fi
  if [ "$want" = fail ] && [ "$code" -eq 0 ]; then ok=0; fi
  case "$out" in *"$text"*) ;; *) ok=0 ;; esac
  if [ "$ok" -eq 1 ]; then printf 'ok   %s\n' "$name"; else
    printf 'FAIL %s (exit %s)\n%s\n' "$name" "$code" "$out"; fails=$((fails + 1)); fi
}

# A systemctl stub so the tests never touch a real user session.
mkdir -p "$work/stub" "$work/home" "$work/rel"
printf '#!/bin/sh\nexit 0\n' > "$work/stub/systemctl"; chmod +x "$work/stub/systemctl"

# Fake release: same layout as the real tarball.
ver=9.9.9
top="harkroom-operator-$ver-linux-x86_64"
mkdir -p "$work/build/$top/bin" "$work/build/$top/share"
printf '#!/bin/sh\necho fake-operator\n' > "$work/build/$top/bin/harkroom-operator"
printf '#!/bin/sh\necho fake-runner\n' > "$work/build/$top/bin/harkroom-runner"
cp "$here/operator@.service.template" "$work/build/$top/share/"
tar -czf "$work/rel/$top.tar.gz" -C "$work/build" "$top"
printf '%s  %s\n' "$(sha "$work/rel/$top.tar.gz")" "$top.tar.gz" > "$work/rel/SHA256SUMS"

run fail "for Linux" "refuses macOS" -- HARKROOM_INSTALL_TEST_UNAME_S=Darwin sh "$script" --version $ver --from-dir "$work/rel"
run fail "unsupported operating system" "refuses other OS" -- HARKROOM_INSTALL_TEST_UNAME_S=FreeBSD sh "$script" --version $ver --from-dir "$work/rel"
run fail "unsupported CPU" "refuses riscv64" -- HARKROOM_INSTALL_TEST_UNAME_M=riscv64 sh "$script" --version $ver --from-dir "$work/rel"
run fail "musl" "refuses musl" -- HARKROOM_INSTALL_TEST_LIBC=musl sh "$script" --version $ver --from-dir "$work/rel"
run fail "too old" "refuses old glibc" -- HARKROOM_INSTALL_TEST_LIBC="glibc 2.31" sh "$script" --version $ver --from-dir "$work/rel"
run fail "does not look like a version" "refuses odd version" -- sh "$script" --version '../x' --from-dir "$work/rel"
run fail "unknown option" "refuses unknown flag" -- sh "$script" --frobnicate

# checksum mismatch: nothing may be installed
mkdir -p "$work/bad"; cp "$work/rel/$top.tar.gz" "$work/bad/"
printf '%064d  %s\n' 0 "$top.tar.gz" > "$work/bad/SHA256SUMS"
run fail "checksum mismatch" "checksum mismatch fails closed" -- sh "$script" --version $ver --from-dir "$work/bad"
: > "$work/bad/SHA256SUMS"
run fail "no entry" "missing checksum entry fails closed" -- sh "$script" --version $ver --from-dir "$work/bad"
if [ -e "$work/home/.local/share/harkroom" ]; then echo "FAIL something was installed after a failed verification"; fails=$((fails + 1)); fi

# archive with a path outside its top directory
mkdir -p "$work/evil/build/other"; : > "$work/evil/build/other/x"
tar -czf "$work/evil/$top.tar.gz" -C "$work/evil/build" other
printf '%s  %s\n' "$(sha "$work/evil/$top.tar.gz")" "$top.tar.gz" > "$work/evil/SHA256SUMS"
run fail "unexpected paths" "refuses archive outside its top dir" -- sh "$script" --version $ver --from-dir "$work/evil"

# install, state survives a re-install, uninstall keeps state
run 0 "installed harkroom-operator v$ver" "installs (aarch64 name mapping: amd64 -> x86_64)" -- HARKROOM_INSTALL_TEST_UNAME_M=amd64 sh "$script" --version v$ver --from-dir "$work/rel"
p="$work/home/.local/share/harkroom"
unit="$work/home/.config/systemd/user/harkroom-operator@.service"
check() { if "$@"; then printf 'ok   %s\n' "$*"; else printf 'FAIL %s\n' "$*"; fails=$((fails + 1)); fi; }
check test -x "$p/bin/harkroom-operator"
check test -x "$p/bin/harkroom-runner"
check test -L "$work/home/.local/bin/harkroom-operator"
check test "$("$work/home/.local/bin/harkroom-operator")" = fake-operator
check grep -q "^ExecStart=$p/bin/harkroom-operator serve --base-url .* --runner-command $p/bin/harkroom-runner " "$unit"
if grep -q '@BIN@\|@RUNNER@' "$unit"; then echo "FAIL placeholders left in the unit"; fails=$((fails + 1)); fi
printf 'BASE_URL=https://chat.example.com\n' > "$work/home/.config/harkroom/operator-abcd1234.env"
# binaries left under the names used before v0.5.358 go away once the unit points at the new names
printf 'old\n' > "$p/bin/harkroom-operator-rs"; printf 'old\n' > "$p/bin/harkroom-runner-rs"
run 0 "installed harkroom-operator v$ver" "re-install is idempotent" -- sh "$script" --version $ver --from-dir "$work/rel"
check test ! -e "$p/bin/harkroom-operator-rs"
check test ! -e "$p/bin/harkroom-runner-rs"
check test -f "$work/home/.config/harkroom/operator-abcd1234.env"
run 0 "removed the harkroom operator" "uninstalls" -- sh "$script" --uninstall
check test ! -e "$p"
check test ! -e "$unit"
check test ! -e "$work/home/.local/bin/harkroom-operator"
check test -f "$work/home/.config/harkroom/operator-abcd1234.env"

# --- sandbox step (bubblewrap, socat, AppArmor) ----------------------------------------------------------------
# PATH holds only stubs and links to the plain tools install.sh uses, so no real sudo / apt-get / bwrap is reached.
mkdir -p "$work/sys"
for t in sh cat cp mv rm mkdir rmdir chmod ln sed awk tar gzip cut tr id readlink mktemp grep head uname getconf \
  sha256sum shasum perl openssl install env ldd cmp; do
  p_="$(command -v "$t" 2>/dev/null || true)"
  case "$p_" in /*) ln -sf "$p_" "$work/sys/$t" ;; esac
done

# bwrap stub: fails like Ubuntu 24.04 while user namespaces are restricted and no profile allows it.
cat > "$work/bwrap.stub" <<'EOF'
#!/bin/sh
echo "bwrap $*" >> "$SB_LOG"
[ -z "${SB_BWRAP_OK:-}" ] || exit 0
[ -z "${SB_BWRAP_FAIL:-}" ] || { echo "bwrap: some other failure" >&2; exit 1; }
if [ "$(cat "$HARKROOM_INSTALL_TEST_USERNS_SYSCTL" 2>/dev/null)" = 1 ] \
  && ! grep -qs 'userns,' "$HARKROOM_INSTALL_TEST_APPARMOR_D/bwrap"; then
  echo "bwrap: setting up uid map: Permission denied" >&2; exit 1
fi
exit 0
EOF

# sb_setup <name>: a fresh machine — no bwrap, no socat, apt-get + sudo present, userns restricted, AppArmor 4.
sb_setup() {
  sb="$work/sb-$1"; mkdir -p "$sb/bin" "$sb/aa/abi" "$sb/aasys" "$sb/home"
  : > "$sb/aa/abi/4.0"; echo 1 > "$sb/userns"; : > "$sb/log"
  printf '#!/bin/sh\necho "sudo $*" >> "$SB_LOG"\nexec "$@"\n' > "$sb/bin/sudo"
  cat > "$sb/bin/apt-get" <<EOF
#!/bin/sh
echo "apt-get \$*" >> "\$SB_LOG"
[ -z "\${SB_APT_FAIL:-}" ] || exit 100
[ "\$1" = install ] || exit 0
for p in "\$@"; do case "\$p" in
  bubblewrap) cp "$work/bwrap.stub" "$sb/bin/bwrap"; chmod +x "$sb/bin/bwrap" ;;
  socat) printf '#!/bin/sh\nexit 0\n' > "$sb/bin/socat"; chmod +x "$sb/bin/socat" ;;
esac; done
EOF
  printf '#!/bin/sh\necho "apparmor_parser $*" >> "$SB_LOG"\n' > "$sb/bin/apparmor_parser"
  chmod +x "$sb/bin/"*
}

# srun <expected text> <name> -- [VAR=value ...]   (extra install.sh flags in $sargs)
srun() {
  text="$1"; name="$2"; shift 3
  set +e
  out="$(env PATH="$sb/bin:$work/sys" HOME="$sb/home" XDG_DATA_HOME= XDG_CONFIG_HOME= SB_LOG="$sb/log" \
    HARKROOM_INSTALL_TEST_UNAME_S=Linux HARKROOM_INSTALL_TEST_UNAME_M=x86_64 HARKROOM_INSTALL_TEST_LIBC="glibc 2.39" \
    HARKROOM_INSTALL_TEST_UID=1000 HARKROOM_INSTALL_TEST_APPARMOR_D="$sb/aa" HARKROOM_INSTALL_TEST_APPARMOR_SYS="$sb/aasys" \
    HARKROOM_INSTALL_TEST_USERNS_SYSCTL="$sb/userns" \
    "$@" sh "$script" --version $ver --from-dir "$work/rel" --no-unit ${sargs:+"$sargs"} 2>&1)"
  code=$?
  set -e
  if [ "$code" -eq 0 ] && case "$out" in *"$text"*) true ;; *) false ;; esac; then printf 'ok   %s\n' "$name"; else
    printf 'FAIL %s (exit %s)\n%s\n' "$name" "$code" "$out"; fails=$((fails + 1)); fi
}
logged() { grep -qF "$1" "$sb/log"; }
nlogged() { if grep -qF "$1" "$sb/log"; then return 1; fi; }

# 1. fresh Ubuntu 24.04: installs both packages with sudo, adds the profile, the check passes
sb_setup fresh
srun "sandbox check ok" "fresh machine: packages + AppArmor profile, then the check passes" --
check logged "sudo apt-get install -y bubblewrap socat"
check logged "sudo install -m 0644"
check logged "apparmor_parser -r $sb/aa/bwrap"
check grep -qF "profile bwrap $(readlink -f "$sb/bin/bwrap") flags=(unconfined)" "$sb/aa/bwrap"
check grep -qF "abi <abi/4.0>," "$sb/aa/bwrap"
case "$out" in *"[sudo] apt-get install -y bubblewrap socat"*) printf 'ok   sudo steps are announced\n' ;;
  *) echo "FAIL sudo steps are not announced"; fails=$((fails + 1)) ;; esac
cp "$sb/aa/bwrap" "$work/profile.first" || : > "$work/profile.first"

# 2. running it again changes nothing and calls no sudo
: > "$sb/log"
srun "sandbox check ok" "re-run is idempotent" --
check nlogged "sudo"
check cmp -s "$work/profile.first" "$sb/aa/bwrap"

# 3. user namespaces not restricted: packages only, no profile
sb_setup open; echo 0 > "$sb/userns"
srun "sandbox check ok" "no userns restriction: no AppArmor profile" --
check logged "sudo apt-get install -y bubblewrap socat"
check test ! -e "$sb/aa/bwrap"
check nlogged "apparmor_parser"

# 3b. bwrap fails for another reason without the restriction: still no profile, a pointer to the error instead
sb_setup other; echo 0 > "$sb/userns"
srun "to see the error" "unrelated bwrap failure: no AppArmor profile" -- SB_BWRAP_FAIL=1
check test ! -e "$sb/aa/bwrap"

# 3c. restricted, but bwrap already works (e.g. the distribution ships a profile): no profile added
sb_setup works
srun "sandbox check ok" "bwrap already works under the restriction: no profile" -- SB_BWRAP_OK=1
check test ! -e "$sb/aa/bwrap"
check nlogged "apparmor_parser"

# 4. an existing profile is never overwritten, even when bwrap still fails
sb_setup keep; cp "$work/bwrap.stub" "$sb/bin/bwrap"; printf '#!/bin/sh\n' > "$sb/bin/socat"; chmod +x "$sb/bin/"*
printf '# mine\n' > "$sb/aa/bwrap"
srun "already exists — leaving it" "existing profile is kept; install still succeeds" --
check grep -qx '# mine' "$sb/aa/bwrap"
check nlogged "sudo"
case "$out" in *"sandbox check failed"*) printf 'ok   failed check is reported\n' ;;
  *) echo "FAIL failed check not reported"; fails=$((fails + 1)) ;; esac

# 4b. another profile already attaches to bwrap (Ubuntu 25.04 ships bwrap-userns-restrict): not doubled
sb_setup distro; cp "$work/bwrap.stub" "$sb/bin/bwrap"; printf '#!/bin/sh\n' > "$sb/bin/socat"; chmod +x "$sb/bin/"*
printf 'profile bwrap %s flags=(attach_disconnected) {}\n' "$(readlink -f "$sb/bin/bwrap")" > "$sb/aa/bwrap-userns-restrict"
srun "bwrap-userns-restrict) — leaving it" "a distribution profile for bwrap is not doubled" --
check test ! -e "$sb/aa/bwrap"
check nlogged "sudo"

# 5. no AppArmor on the machine: skipped with a hint, install still succeeds
sb_setup noaa; rmdir "$sb/aasys"
srun "AppArmor tools are missing" "no AppArmor: profile skipped, hint printed" --
check test ! -e "$sb/aa/bwrap"
check nlogged "apparmor_parser"

# 6. --no-sandbox-deps: no sudo at all, the check still runs and says what to run
sb_setup off
sargs=--no-sandbox-deps
srun "sudo apt-get install -y bubblewrap socat" "--no-sandbox-deps runs no sudo and prints the command" --
sargs=
check nlogged "sudo"
check test ! -e "$sb/aa/bwrap"
# the packages are there but the restriction is not lifted: the profile is printed, not written
cp "$work/bwrap.stub" "$sb/bin/bwrap"; printf '#!/bin/sh\n' > "$sb/bin/socat"; chmod +x "$sb/bin/"*
sargs=--no-sandbox-deps
srun "save these lines as $sb/aa/bwrap" "--no-sandbox-deps prints the AppArmor profile instead of writing it" --
sargs=
check nlogged "sudo"
check test ! -e "$sb/aa/bwrap"
case "$out" in *"userns,"*) printf 'ok   printed profile has the userns rule\n' ;;
  *) echo "FAIL printed profile lacks the userns rule"; fails=$((fails + 1)) ;; esac
case "$out" in *"sandbox check failed"*) printf 'ok   --no-sandbox-deps still runs the check\n' ;;
  *) echo "FAIL --no-sandbox-deps skipped the check"; fails=$((fails + 1)) ;; esac
sb_setup offenv
srun "sudo apt-get install -y bubblewrap socat" "HARKROOM_SANDBOX_DEPS=off runs no sudo" -- HARKROOM_SANDBOX_DEPS=off
check nlogged "sudo"

# 7. no apt-get (e.g. Fedora): only the command to run
sb_setup dnf; rm "$sb/bin/apt-get"; printf '#!/bin/sh\necho "dnf $*" >> "$SB_LOG"\n' > "$sb/bin/dnf"; chmod +x "$sb/bin/dnf"
srun "sudo dnf install -y bubblewrap socat" "dnf systems get the install command" --
check nlogged "sudo"

# 8. apt-get fails: retried after update, then a hint — the install itself still succeeds
sb_setup aptfail
srun "could not install bubblewrap socat" "apt failure does not stop the install" -- SB_APT_FAIL=1
check logged "sudo apt-get update"
check test -x "$sb/home/.local/share/harkroom/bin/harkroom-operator"

# 9. no sudo and not root: nothing runs as root, the commands are printed
sb_setup nosudo; rm "$sb/bin/sudo"
srun "sudo apt-get install -y bubblewrap socat" "without sudo the commands are printed" --
check nlogged "apt-get"

# 10. root: no sudo prefix needed
sb_setup root
srun "sandbox check ok" "as root the steps run without sudo" -- HARKROOM_INSTALL_TEST_UID=0
check nlogged "sudo"
check logged "apt-get install -y bubblewrap socat"
check test -f "$sb/aa/bwrap"

if [ "$fails" -ne 0 ]; then printf '%s test(s) failed\n' "$fails"; exit 1; fi
echo "all install.sh tests passed"
