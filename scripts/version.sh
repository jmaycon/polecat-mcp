#!/bin/bash
# Prints the version to publish. The tags in Git are the record; the commits since the last one decide what comes next:
# a breaking change raises the first number (the second before 1.0), feat the second, everything else the third.
set -euo pipefail
asked=${1:-}
current=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
last=$(git tag --list 'v[0-9]*.[0-9]*.[0-9]*' --sort=-v:refname | head -1)
if [[ -n $asked ]]; then
    [[ $asked =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || { echo "not a version like 1.2.3: $asked" >&2; exit 2; }
    newest=$(printf '%s\n' "$asked" "${last#v}" | sort -V | tail -1)
    [[ -z $last || $asked != "${last#v}" && $newest == "$asked" ]] || { echo "$asked must be higher than ${last#v}" >&2; exit 2; }
    echo "$asked"
elif [[ -z $last ]]; then
    echo "$current"
elif [[ $(git rev-list -n1 "$last") == $(git rev-parse HEAD) ]]; then
    echo "${last#v}" # nothing new: an interrupted release of this version may continue
else
    IFS=. read -r major minor patch <<< "${last#v}"
    subjects=$(git log --format=%s "$last..HEAD")
    bodies=$(git log --format=%b "$last..HEAD")
    if grep -qE '^[a-z]+(\([^)]*\))?!:' <<< "$subjects" || grep -qE '^BREAKING[ -]CHANGE:' <<< "$bodies"; then
        if ((major)); then echo "$((major + 1)).0.0"; else echo "0.$((minor + 1)).0"; fi
    elif grep -qE '^feat(\([^)]*\))?:' <<< "$subjects"; then
        echo "$major.$((minor + 1)).0"
    else
        echo "$major.$minor.$((patch + 1))"
    fi
fi
