#!/usr/bin/env bash
# Deploy vector-obsidian-server over ssh:
#
#     deploy/deploy.sh user@host [config.toml]
#
# Everything is compiled here (cargo-zigbuild, for the server's CPU and glibc). Only the binary is
# uploaded on every run; the config (default ./config.toml) and the systemd unit are uploaded only
# when the server does not have them yet. Database migrations run on the server, with the service
# stopped, before it is started again.
#
# On first install the server also creates the service user and directories, and downloads ONNX
# Runtime and the embedding model itself (pinned URLs, sha256-checked) unless provider = "hash".
# The remote user must be root or able to sudo. Needs locally: rustup/cargo, zig, cargo-zigbuild.
set -euo pipefail

APP=vector-obsidian-server
HOST=${1:?usage: deploy/deploy.sh user@host [config.toml]}
REPO=$(cd "$(dirname "$0")/.." && pwd)
CONFIG=${2:-$REPO/config.toml}

die() { echo "deploy: $*" >&2; exit 1; }
PATH=$HOME/.cargo/bin:$PATH
for tool in cargo rustup zig cargo-zigbuild; do
    command -v "$tool" >/dev/null || die "needs $tool locally (rustup, brew install zig, cargo install cargo-zigbuild)"
done

# One ssh connection for the whole run (one key/password prompt).
CTL=$(mktemp -d /tmp/vos-deploy.XXXXXX)  # short: socket paths are limited to 104 bytes
SSH_OPTS=(-o ControlMaster=auto -o "ControlPath=$CTL/%C" -o ControlPersist=120)
trap 'ssh "${SSH_OPTS[@]}" -O exit "$HOST" 2>/dev/null; rm -rf "$CTL"' EXIT
# shellcheck disable=SC2029  # $APP and $STAGE are meant to expand here
rsh() { ssh "${SSH_OPTS[@]}" "$HOST" "$@"; }

echo "==> probing $HOST"
PROBE=$(rsh "uname -m; v=\$(getconf GNU_LIBC_VERSION 2>/dev/null); echo \"\${v#glibc }\" | grep . || echo none
    test -e /etc/$APP/config.toml && echo yes || echo no; test -e /etc/systemd/system/$APP.service && echo yes || echo no") ||
    die "cannot reach $HOST"
read -r -d '' ARCH GLIBC HAS_CONFIG HAS_UNIT <<<"$PROBE" || true  # four lines, read up to the end
case $ARCH in
    x86_64) TARGET=x86_64-unknown-linux-gnu ;;
    aarch64 | arm64) TARGET=aarch64-unknown-linux-gnu ;;
    *) die "unsupported server architecture: $ARCH" ;;
esac
[[ $GLIBC =~ ^2\.[0-9]+$ ]] || die "the server needs glibc (ONNX Runtime is loaded at runtime); found: $GLIBC"
[[ $HAS_CONFIG == yes || -f $CONFIG ]] || die "first install needs a config: cp config.toml.example config.toml and edit it"
echo "    $ARCH, glibc $GLIBC, config on server: $HAS_CONFIG"

# Build against the server's glibc, capped at 2.31: older-glibc binaries run on newer systems, and
# zig may not know the newest glibc versions yet.
BUILD_GLIBC=$GLIBC; (( ${GLIBC#2.} > 31 )) && BUILD_GLIBC=2.31
echo "==> building $TARGET (glibc $BUILD_GLIBC)"
grep -qx "$TARGET" < <(rustup target list --installed) || rustup target add "$TARGET"
(cd "$REPO" && cargo zigbuild --release --locked -p "$APP" --target "$TARGET.$BUILD_GLIBC")
BIN=$REPO/target/$TARGET/release/$APP

echo "==> uploading"
STAGE=$(rsh mktemp -d)
FILES=("$BIN")
[[ $HAS_CONFIG == yes ]] || { cp "$CONFIG" "$CTL/config.toml"; FILES+=("$CTL/config.toml"); echo "    + config $CONFIG (first install)"; }
[[ $HAS_UNIT == yes ]] || { FILES+=("$REPO/deploy/$APP.service"); echo "    + systemd unit (first install)"; }
scp -q "${SSH_OPTS[@]}" "${FILES[@]}" "$HOST:$STAGE/"

rsh "cat > $STAGE/remote.sh" <<'REMOTE'
set -euo pipefail
APP=vector-obsidian-server STAGE=$1 ARCH=$2
BIN=/usr/local/bin/$APP CFG=/etc/$APP/config.toml OPT=/opt/$APP
trap 'rm -rf "$STAGE"' EXIT
if [ "$(id -u)" -eq 0 ]; then SUDO=; as_app() { runuser -u "$APP" -- "$@"; }
else SUDO=sudo; as_app() { sudo -u "$APP" -- "$@"; }; fi

# cfg SECTION KEY DEFAULT: a value from the server's config.toml
cfg() {
    local v
    # shellcheck disable=SC2016  # awk program
    v=$($SUDO awk -v s="[$1]" -v k="$2" '
        /^[[:space:]]*\[/ { sec = $0; gsub(/[[:space:]]/, "", sec); next }
        sec == s { line = $0; sub(/#.*/, "", line)
            if (match(line, "^[[:space:]]*" k "[[:space:]]*=")) {
                v = substr(line, RLENGTH + 1); gsub(/^[[:space:]"]+|[[:space:]"]+$/, "", v); print v; exit } }' "$CFG")
    echo "${v:-$3}"
}
# fetch URL SHA256 DEST: download, verify, install
fetch() {
    local tmp; tmp=$(mktemp -p "$STAGE")
    echo "    downloading $(basename "$3")"
    if command -v curl >/dev/null; then curl -fsSL -o "$tmp" "$1"; else wget -qO "$tmp" "$1"; fi
    echo "$2  $tmp" | sha256sum -c --quiet - || { echo "checksum mismatch: $1" >&2; exit 1; }
    $SUDO install -D -m 0644 "$tmp" "$3"
}

echo "==> preparing the server"
id -u "$APP" >/dev/null 2>&1 || $SUDO useradd --system --home-dir "/var/lib/$APP" --shell /usr/sbin/nologin "$APP"
if [ -f "$STAGE/config.toml" ] && [ ! -e "$CFG" ]; then
    $SUDO install -D -m 0640 -o root -g "$APP" "$STAGE/config.toml" "$CFG"
fi
db_dir=$(dirname "$(cfg database path "/var/lib/$APP/kb.db")")
vault=$(cfg vault root "/var/lib/$APP/vault")
for d in "$db_dir" "$vault"; do
    [ -d "$d" ] || $SUDO install -d -o "$APP" -g "$APP" -m 0750 "$d"
done
as_app test -w "$vault" || echo "    WARNING: $APP cannot write to the vault $vault (Specs/Attachments API will fail)"

if [ "$(cfg embeddings provider onnx)" = onnx ]; then
    # ONNX Runtime 1.32.0, the version the end-to-end test ran with (the ort crate rejects 1.20).
    # A library at the default path is replaced when it is not this build; a custom path is left alone.
    ort=$(cfg embeddings ort_dylib_path "$OPT/lib/libonnxruntime.so") ort_ver=1.32.0
    case $ARCH in
        x86_64) ort_arch=x64 ort_tgz=bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503 ort_so=4213d6d8c42ac4754865849cb139d31fc39127db6a326babf90bbc81a6eb52fc ;;
        *) ort_arch=aarch64 ort_tgz=81a46251dd90da4122f4b9ceb4433f836fbc79ee1eddffca7c09033af81a1939 ort_so=fd1db07c49cb1ad11370ef4393a405eef959fa9622fb5b2880f85d025757e719 ;;
    esac
    if [ ! -e "$ort" ] || { [ "$ort" = "$OPT/lib/libonnxruntime.so" ] && ! echo "$ort_so  $ort" | sha256sum -c --quiet - >/dev/null 2>&1; }; then
        fetch "https://github.com/microsoft/onnxruntime/releases/download/v$ort_ver/onnxruntime-linux-$ort_arch-$ort_ver.tgz" "$ort_tgz" "$STAGE/ort.tgz"
        tar -xzf "$STAGE/ort.tgz" -C "$STAGE"
        $SUDO install -D -m 0644 "$STAGE/onnxruntime-linux-$ort_arch-$ort_ver/lib/libonnxruntime.so.$ort_ver" "$ort"
    fi
    hf=https://huggingface.co/Xenova/paraphrase-multilingual-MiniLM-L12-v2/resolve/2c4055b12046f11709e9df2c122e59ffbdc2f900
    model=$(cfg embeddings model_path "$OPT/models/paraphrase-multilingual-MiniLM-L12-v2-int8.onnx")
    tokenizer=$(cfg embeddings tokenizer_path "$OPT/models/tokenizer.json")
    [ -e "$model" ] || fetch "$hf/onnx/model_quantized.onnx" 66fc00f5f29afcaff34092e1bdd20008ca3918265a82fb9695a551e510cc4ebc "$model"
    [ -e "$tokenizer" ] || fetch "$hf/tokenizer.json" b60b6b43406a48bf3638526314f3d232d97058bc93472ff2de930d43686fa441 "$tokenizer"
fi

if [ -f "$STAGE/$APP.service" ]; then
    $SUDO install -m 0644 "$STAGE/$APP.service" "/etc/systemd/system/$APP.service"
    $SUDO systemctl daemon-reload
    $SUDO systemctl enable --quiet "$APP"
fi

echo "==> installing the binary"
$SUDO install -m 0755 "$STAGE/$APP" "$BIN.new"
"$BIN.new" --version >/dev/null || { $SUDO rm -f "$BIN.new"; echo "the new binary does not run on this server" >&2; exit 1; }
$SUDO systemctl stop "$APP" 2>/dev/null || true
[ -e "$BIN" ] && $SUDO cp -p "$BIN" "$BIN.prev"
$SUDO mv -f "$BIN.new" "$BIN"

echo "==> migrating the database"
if ! as_app "$BIN" --config "$CFG" migrate; then
    echo "migration failed: restoring the previous binary" >&2
    [ -e "$BIN.prev" ] && $SUDO mv -f "$BIN.prev" "$BIN" && $SUDO systemctl start "$APP"
    exit 1
fi

echo "==> starting"
$SUDO systemctl start "$APP"
host=$(cfg server host 127.0.0.1); case $host in 0.0.0.0 | "::" | "[::]") host=127.0.0.1 ;; esac
url="http://$host:$(cfg server port 8080)/health"
healthy() { if command -v curl >/dev/null; then curl -fsS -o /dev/null "$url"; else wget -qO /dev/null "$url"; fi; }
for _ in $(seq 60); do
    if healthy 2>/dev/null; then
        echo "==> $("$BIN" --version) is up: $url"
        exit 0
    fi
    sleep 1
done
$SUDO journalctl -u "$APP" -n 30 --no-pager >&2 || true
echo "not healthy after 60 s. Previous binary: $BIN.prev (if this deploy added a migration, revert it with: $BIN --config $CFG migrate --revert)" >&2
exit 1
REMOTE

ssh -t "${SSH_OPTS[@]}" "$HOST" "bash $STAGE/remote.sh $STAGE $ARCH"
