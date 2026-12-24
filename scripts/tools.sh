# Sourced by the other scripts. Puts tools that this project needs into target/tools; installs nothing on the host.
tools=$PWD/target/tools

# crane builds and sends images without a Docker daemon.
get_crane() {
    crane=$tools/crane-0.22.1/crane
    [[ ! -x $crane ]] || return 0
    local dir
    mkdir -p "$tools"
    dir=$(mktemp -d "$tools/get.XXXXXX")
    curl --proto '=https' --retry 3 -fsSL -o "$dir/crane.tgz" \
        https://github.com/google/go-containerregistry/releases/download/v0.22.1/go-containerregistry_Linux_x86_64.tar.gz
    echo "0ab7a1d6932a213aed964ce97666c3077fe691c8606413674a8b3e0b9ec4cda0  $dir/crane.tgz" | sha256sum -c --quiet
    tar xzf "$dir/crane.tgz" -C "$dir" crane
    mkdir -p "${crane%/*}"
    mv "$dir/crane" "$crane"
    rm -rf -- "${dir:?}"
}
