"""Asks osv.dev for known vulnerabilities in the libraries of Cargo.lock. Fails when there is one."""

import json, sys, tomllib, urllib.request

ACCEPTED = {}  # "RUSTSEC-…": "why it does not matter here"


def ask(path, body=None):
    request = urllib.request.Request("https://api.osv.dev/v1/" + path, body and json.dumps(body).encode(), {"content-type": "application/json"})
    return json.load(urllib.request.urlopen(request, timeout=30))


packages = [p for p in tomllib.load(open("Cargo.lock", "rb"))["package"] if "source" in p]
queries = [{"package": {"name": p["name"], "ecosystem": "crates.io"}, "version": p["version"]} for p in packages]
bad = False
for p, result in zip(packages, ask("querybatch", {"queries": queries})["results"], strict=True):
    for entry in result.get("vulns", []):
        details = ask("vulns/" + entry["id"])
        kinds = {a.get("database_specific", {}).get("informational") for a in details.get("affected", [])}
        note = ACCEPTED.get(entry["id"]) or ("not a vulnerability" if kinds <= {"unmaintained", "notice"} else None)
        bad |= note is None
        print(p["name"], p["version"], entry["id"], details.get("summary", ""), f"({note})" if note else "", file=sys.stderr)
print(f"{len(packages)} libraries checked")
sys.exit(bad)
