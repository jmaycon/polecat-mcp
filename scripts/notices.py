"""Prints the licence texts of every library inside the program. People who get the image must get these too."""

import hashlib, json, pathlib, re, subprocess, sys

data = json.loads(
    subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", "x86_64-unknown-linux-gnu"])
)
packages = {p["id"]: p for p in data["packages"]}
needs = {n["id"]: [d["pkg"] for d in n["deps"] if any(k["kind"] is None for k in d["dep_kinds"])] for n in data["resolve"]["nodes"]}
root = data["resolve"]["root"]
seen, todo = {root}, [root]
while todo:
    for dep in needs[todo.pop()]:
        if dep not in seen:
            seen.add(dep)
            todo.append(dep)

texts, lines = {}, []
for p in sorted((packages[i] for i in seen - {root}), key=lambda p: (p["name"], p["version"])):
    folder = pathlib.Path(p["manifest_path"]).parent
    numbers = []
    for file in sorted(folder.iterdir()):
        if file.is_file() and re.match(r"(licen[cs]e|copying|notice|copyright|unlicense)", file.name, re.I):
            text = file.read_text(errors="replace").strip()
            numbers.append(texts.setdefault(hashlib.sha256(text.encode()).digest(), (len(texts) + 1, text))[0])
    if not p["license"] and not numbers:
        sys.exit(f"{p['name']} {p['version']} has no licence")
    source = f"https://crates.io/crates/{p['name']}/{p['version']}"
    lines.append(f"{p['name']} {p['version']}: {p['license'] or 'see text'}; texts {numbers or 'not in the package'}; source {source}")
print("polecat-mcp contains the Rust standard library (MIT OR Apache-2.0, https://github.com/rust-lang/rust) and these libraries.\n")
print("\n".join(lines))
for number, text in texts.values():
    print(f"\n\n===== Text {number} =====\n\n{text}")
