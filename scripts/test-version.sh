#!/bin/bash
# Which version comes next, tried in a Git repository that exists only for this run.
set -euo pipefail
script=$PWD/scripts/version.sh
work=$(mktemp -d)
trap 'rm -rf -- "${work:?}"' EXIT
cd "$work"
git init -q -b main .
commit() { git -c user.name=t -c user.email=t@localhost commit -q --allow-empty "$@"; }
is() { local got; got=$(bash "$script" "${@:2}" 2>/dev/null) || got=refused; [[ $got == "$1" ]] || { echo "expected $1, got $got (line ${BASH_LINENO[0]})" >&2; exit 1; }; }
echo 'version = "0.1.0"' > Cargo.toml
commit -m 'feat: start'; is 0.1.0; is 0.5.0 0.5.0
git tag v0.1.0; is 0.1.0; is refused 0.1.0; is refused 0.0.9; is refused v2; is refused 01.0.0
commit -m 'docs: words'; is 0.1.1
commit -m 'fix(read): bug'; is 0.1.1
commit -m 'feat(find): more'; is 0.2.0
commit -m 'refactor!: other names'; is 0.2.0; is 1.0.0 1.0.0
git tag v0.9.0; git tag v0.10.0; git tag vnext; commit -m 'fix: x'; is 0.10.1
git tag v1.2.3; commit -m 'fix: y' -m 'BREAKING CHANGE: z'; is 2.0.0
echo 'version rules: ok'
