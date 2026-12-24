#!/bin/bash
# Publishes the next version: checks, image, commit and tag in Git, then Docker Hub. Safe to run again after a failure.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/tools.sh
image=${POLECAT_IMAGE:-docker.io/jmaycon/polecat-mcp} # another registry is for trying this script
# Distroless "nonroot" of Debian 13: C libraries and root certificates, no shell. Renew it now and then for its fixes.
base=gcr.io/distroless/cc-debian13@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd
dry=
[[ ${1:-} != --dry-run ]] || { dry=1; shift; }
die() { echo "$*" >&2; exit 1; }

[[ $(uname -m) == x86_64 ]] || die 'This builds images for x86_64 only.'
[[ -z $(git status --porcelain) ]] || die 'Commit or remove your changes first.'
if [[ -z $dry ]]; then
    [[ $(git branch --show-current) == main ]] || die 'Publish from main.'
    git fetch -q --tags origin main
    git merge-base --is-ancestor FETCH_HEAD HEAD || die 'GitHub has newer commits. Run: git pull --ff-only'
fi
gitleaks=$(command -v gitleaks || echo "$HOME/.local/bin/gitleaks")
[[ -x $gitleaks ]] || die 'Install gitleaks: it looks for secrets before anything becomes public.'
"$gitleaks" git --no-banner --redact=100 . > /dev/null 2>&1 || die 'gitleaks found a possible secret. Run: gitleaks git -v --redact=100 .'
work=$(mktemp -d)
registry=
finish() {
    [[ -z $registry ]] || kill "$registry" 2>/dev/null || :
    [[ -n ${committed:-} ]] || git checkout -q -- Cargo.toml Cargo.lock
    rm -rf -- "${work:?}"
}
trap finish EXIT

get_crane
if [[ -z $dry && $image == docker.io/* ]]; then
    # The token lives in a private folder that disappears at the end.
    [[ -t 0 ]] || die 'Run this in a terminal: it asks for the Docker Hub token.'
    export DOCKER_CONFIG=$work/docker
    echo 'Docker Hub access token of jmaycon, with "Read & Write": https://app.docker.com/settings/personal-access-tokens'
    read -rsp 'Token (it stays hidden): ' token
    echo
    [[ -n $token ]] || die 'Nothing entered.'
    printf %s "$token" | "$crane" auth login docker.io -u jmaycon --password-stdin 2> /dev/null
    unset token
fi
version=$(bash scripts/version.sh "${1:-}")
echo "Version $version"

# A published version is never replaced.
if [[ -z $dry ]] && "$crane" digest "$image:$version" > /dev/null 2> "$work/error"; then
    [[ $(git rev-parse -q --verify "v$version^{commit}") == $(git rev-parse HEAD) ]] || die "$image:$version exists already."
    git push -q --atomic origin main "v$version"
    "$crane" tag "$image:$version" latest 2> /dev/null
    echo "Nothing new: $image:$version is published."
    exit
fi
! grep -qsiE 'unauthorized|incorrect username or password' "$work/error" || die 'Docker Hub did not accept the token. Nothing was published.'
[[ -n $dry ]] || grep -qE 'MANIFEST_UNKNOWN|NAME_UNKNOWN' "$work/error" || die "Cannot ask the registry: $(tail -1 "$work/error")"

sed -i "0,/^version = .*/s//version = \"$version\"/" Cargo.toml
cargo update -q --offline -p polecat-mcp

# The checks and the build do not depend on each other. Paths of this machine stay out of the program.
map="$HOME=/build"
(
    RUSTFLAGS="--remap-path-prefix=$map" CFLAGS="-ffile-prefix-map=$map" CARGO_TARGET_DIR=target/image cargo build -q --release --locked
) > "$work/build.log" 2>&1 & build=$!
bash scripts/test.sh > "$work/test.log" 2>&1 & tests=$!
failed=
python3 -I scripts/audit.py || failed=1
wait "$build" || { failed=1; tail -40 "$work/build.log" >&2; }
wait "$tests" || { failed=1; tail -60 "$work/test.log" >&2; }
[[ -z $failed ]] || die 'Checks failed. Nothing was published.'
echo 'Checks passed'

program=target/image/release/polecat-mcp
install -D -m 755 "$program" "$work/layer/usr/local/bin/polecat-mcp"
mkdir -p "$work/layer/usr/share/doc/polecat-mcp"
cp LICENSE "$work/layer/usr/share/doc/polecat-mcp/"
python3 -I scripts/notices.py > "$work/layer/usr/share/doc/polecat-mcp/THIRD-PARTY.txt"
! grep -rqF "$HOME" "$work/layer" || die 'The image contains paths of this machine.'
tar -C "$work/layer" --sort=name --owner=0 --group=0 --numeric-owner --mode=u=rwx,go=rx --mtime=@0 -cf "$work/layer.tar" usr

# The image is put together in a registry on this machine, and tried, before anything leaves it.
port=$(python3 -Ic 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
"$crane" registry serve --address "127.0.0.1:$port" > "$work/registry.log" 2>&1 & registry=$!
for _ in $(seq 50); do ! curl -fs -o /dev/null "http://127.0.0.1:$port/v2/" || break; sleep 0.1; done
local=127.0.0.1:$port/polecat-mcp:$version
"$crane" append --platform linux/amd64 -b "$base" -f "$work/layer.tar" -t "$local" > /dev/null 2>> "$work/registry.log"
"$crane" mutate "$local" -t "$local" --entrypoint /usr/local/bin/polecat-mcp --exposed-ports 8738/tcp \
    -e POLECAT_LISTEN=0.0.0.0:8738 -l org.opencontainers.image.title=polecat-mcp -l "org.opencontainers.image.version=$version" \
    -l org.opencontainers.image.licenses=MIT -l org.opencontainers.image.source=https://github.com/jmaycon/polecat-mcp > /dev/null 2>> "$work/registry.log"
[[ $("$crane" config "$local" | jq -r .config.User) == 65532 ]] || die 'The image would not run as an ordinary user.'
mkdir "$work/root"
"$crane" export "$local" - | tar -x -C "$work/root" --no-same-owner
said=$(bwrap --unshare-all --die-with-parent --clearenv --ro-bind "$work/root" / /usr/local/bin/polecat-mcp --version)
[[ $said == "polecat-mcp $version" ]] || die "The image does not work: $said"
echo "Image works: $("$crane" digest "$local")"
if [[ -n $dry ]]; then echo 'Dry run: nothing was changed or sent.'; exit; fi

if ! git diff --quiet; then git commit -q -m "chore(release): v$version" -- Cargo.toml Cargo.lock; fi
committed=1
git rev-parse -q --verify "refs/tags/v$version" > /dev/null || git tag -a "v$version" -m "v$version"
git push -q --atomic origin main "v$version"
"$crane" copy "$local" "$image:$version" 2> "$work/push.log" ||
    die "$(tail -3 "$work/push.log")"$'\n'"Git has v$version, Docker Hub does not. Correct the problem and run the same command again."
"$crane" tag "$image:$version" latest 2> /dev/null || die 'The version is published, but "latest" did not move. Run: just publish'
echo "Published $image:$version and :latest"
