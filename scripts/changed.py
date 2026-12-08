# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0

"""What a branch's changes can affect: the plan of `scripts/test-changed.sh`.

    python3 scripts/changed.py <base commit>

Prints one line for each thing to run, and nothing else:

    test <crate>   `cargo test -p <crate>`
    workspace      `cargo test --workspace`, in place of every `test` line
    model          the loom model checks, `scripts/test-model.sh`
    linux          the real-kernel checks, `scripts/test-linux.sh`
    selftest       this file's own tests, `scripts/changed_test.py`

A file is changed when it differs between <base commit> and the working
tree, committed or not, or is new and not ignored. What it affects:

- A crate's own file: under `tests/`, `benches/` or `examples/`, that crate's
  tests; anywhere else (`src/`, its manifest, a build script), the crate and
  every workspace crate that builds on it, through normal and build
  dependencies, and every crate that has one of those as a dev-dependency.
- A file another crate compiles in (`#[path]`, `include_str!`,
  `include_bytes!`) or names in a string, by its path from the root: that
  crate as well, as if its own file at the place that names it changed.
- `Cargo.lock`: the crates that build any package whose entry changed.
- The root `Cargo.toml`: in `[workspace.dependencies]`, the crates that
  name a changed entry; anywhere else, the whole workspace. So for
  `.cargo/config.toml`, which can change how everything is built.
- The model checks run when a crate they test (`-p` in
  `scripts/test-model.sh`) is tested, or the script changed; the
  real-kernel checks when the check programs (`longshore-bench`'s
  binaries) or the facade's tests (its `e2e`) are, or their scripts.
"""

import json
import os
import re
import subprocess
import sys
import tomllib

LOCAL = ("tests/", "benches/", "examples/")
EVERYTHING = {".cargo/config.toml", "rust-toolchain", "rust-toolchain.toml"}
MODEL_SCRIPT = "scripts/test-model.sh"
LINUX_SCRIPTS = {"scripts/test-linux.sh", "scripts/linux-checks.sh", "scripts/test-hosts"}
CHECK_PROGRAMS = "longshore-bench"
E2E = "longshore"
SELF = {"scripts/changed.py", "scripts/changed_test.py", "scripts/test-changed.sh"}
INCLUDE = re.compile(r'(?:#\[path\s*=\s*|include_(?:str|bytes)!\(\s*)"([^"]+)"')


def git(*args):
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout


def changed_files(base):
    """Every path that differs from `base`, committed or not, or is new."""
    names = git("diff", "--name-only", base).splitlines()
    names += git("ls-files", "--others", "--exclude-standard").splitlines()
    return sorted(set(n for n in names if n))


def members(meta):
    """Each workspace crate: its directory from the root and its edges
    `(dependency, kind)` to other workspace crates, kind None, "dev" or "build"."""
    root = meta["workspace_root"].rstrip("/") + "/"
    names = {p["name"] for p in meta["packages"] if p["id"] in meta["workspace_members"]}
    crates = {}
    for p in meta["packages"]:
        if p["name"] not in names:
            continue
        crate_dir = os.path.dirname(p["manifest_path"]).removeprefix(root)
        edges = {(d["name"], d["kind"]) for d in p["dependencies"]
                 if d["name"] in names and d["name"] != p["name"]}
        uses = {(d.get("rename") or d["name"], d["kind"]) for d in p["dependencies"]}
        crates[p["name"]] = {"dir": crate_dir + "/", "edges": edges, "uses": uses}
    return crates


def owner(path, crates):
    """The crate whose directory holds `path`, and whether the file is one of
    its tests, benchmarks or examples only (`True`)."""
    best = None
    for name, c in crates.items():
        if path.startswith(c["dir"]) and (best is None or len(c["dir"]) > len(crates[best]["dir"])):
            best = name
    if best is None:
        return None
    return best, path[len(crates[best]["dir"]):].startswith(LOCAL)


def references(sources, crates):
    """What each crate's Rust files take from elsewhere: a list of
    `(path or directory/, crate, local)`. `sources` maps a path to its text."""
    refs = []
    for path, text in sources.items():
        own = owner(path, crates)
        if own is None:
            continue
        crate, local = own
        here = os.path.dirname(path)
        for m in INCLUDE.finditer(text):
            target = os.path.normpath(os.path.join(here, m.group(1)))
            if os.path.basename(target) == "mod.rs":
                refs.append((os.path.dirname(target) + "/", crate, local))
            else:
                refs.append((target, crate, local))
                refs.append((target.removesuffix(".rs") + "/", crate, local))
    return refs


def named(path, sources, crates):
    """The crates whose Rust code holds `path`, from the root, in a string."""
    pattern = re.compile(r'"[^"\n]*' + re.escape(path) + r'[^"\n]*"')
    found = set()
    for source, text in sources.items():
        own = owner(source, crates)
        if own is None or path not in text or path.startswith(crates[own[0]]["dir"]):
            continue
        for line in text.splitlines():
            if not line.lstrip().startswith("//") and pattern.search(line):
                found.add(own)
                break
    return found


def lock_changes(old, new):
    """The `(name, version)` of every package whose `Cargo.lock` entry was
    added, removed or changed."""
    def entries(text):
        packages = tomllib.loads(text).get("package", []) if text else []
        return {json.dumps(p, sort_keys=True): (p["name"], p["version"]) for p in packages}
    a, b = entries(old), entries(new)
    return {a[k] for k in a.keys() - b.keys()} | {b[k] for k in b.keys() - a.keys()}


def lock_affected(resolved, changed, crates):
    """The crates that build a changed package: `(crate, local)`, local when
    only their dev-dependencies reach it. `resolved` is `cargo metadata`'s
    output with dependencies."""
    ids = {p["id"]: (p["name"], p["version"]) for p in resolved["packages"]}
    nodes = {n["id"]: n["deps"] for n in resolved["resolve"]["nodes"]}

    def reaches(starts):
        seen, todo = set(), list(starts)
        while todo:
            node = todo.pop()
            if node in seen:
                continue
            seen.add(node)
            if ids[node] in changed:
                return True
            todo += [d["pkg"] for d in nodes[node]
                     if any(k["kind"] != "dev" for k in d["dep_kinds"])]
        return False

    found = set()
    for node, deps in nodes.items():
        name = ids[node][0]
        if name not in crates:
            continue
        if ids[node] in changed:
            found.add((name, False))
            continue
        normal = [d["pkg"] for d in deps if any(k["kind"] != "dev" for k in d["dep_kinds"])]
        dev = [d["pkg"] for d in deps if any(k["kind"] == "dev" for k in d["dep_kinds"])]
        if reaches(normal):
            found.add((name, False))
        elif reaches(dev):
            found.add((name, True))
    return found


def manifest_affected(old, new, crates):
    """What a change of the root manifest affects: `None` for everything,
    else the `(crate, local)` naming a changed workspace dependency."""
    a = tomllib.loads(old) if old else {}
    b = tomllib.loads(new) if new else {}
    deps_a = a.get("workspace", {}).pop("dependencies", {})
    deps_b = b.get("workspace", {}).pop("dependencies", {})
    if a != b:
        return None
    names = {k for k in deps_a.keys() | deps_b.keys() if deps_a.get(k) != deps_b.get(k)}
    found = set()
    for crate, c in crates.items():
        kinds = {kind for use, kind in c["uses"] if use in names}
        if kinds - {"dev"}:
            found.add((crate, False))
        elif kinds:
            found.add((crate, True))
    return found


def affected(crates, lib, local):
    """Closes the changed crates over the workspace's edges: what builds on a
    changed library is changed with it; what tests with one is tested."""
    built = set(lib)
    grew = True
    while grew:
        grew = False
        for crate, c in crates.items():
            if crate not in built and any(d in built and k != "dev" for d, k in c["edges"]):
                built.add(crate)
                grew = True
    tested = built | set(local)
    tested |= {crate for crate, c in crates.items() if any(d in built for d, _ in c["edges"])}
    return built, tested


def plan(changed, crates, sources, model_crates, lock=None, manifest=None):
    """The plan's lines for the changed paths. `lock` is the set
    `lock_affected` found, `manifest` what `manifest_affected` did (None for
    everything); both are None when the file did not change."""
    lib, local, everything = set(), set(), False
    refs = references(sources, crates)
    for path in changed:
        if path in EVERYTHING:
            everything = True
        own = owner(path, crates)
        hits = {own} if own else set()
        hits |= {(crate, loc) for ref, crate, loc in refs
                 if path == ref or (ref.endswith("/") and path.startswith(ref))}
        hits |= named(path, sources, crates)
        for crate, loc in hits:
            (local if loc else lib).add(crate)
    for crate, loc in lock or set():
        (local if loc else lib).add(crate)
    if "Cargo.toml" in changed:
        if manifest is None:
            everything = True
        else:
            for crate, loc in manifest:
                (local if loc else lib).add(crate)
    lines = []
    if everything:
        built, tested = set(crates), set(crates)
        lines.append("workspace")
    else:
        built, tested = affected(crates, lib, local)
        lines += [f"test {crate}" for crate in sorted(tested)]
    if tested & model_crates or MODEL_SCRIPT in changed:
        lines.append("model")
    if CHECK_PROGRAMS in built or E2E in tested or LINUX_SCRIPTS & set(changed):
        lines.append("linux")
    if SELF & set(changed):
        lines.append("selftest")
    return lines


def read(path):
    try:
        with open(path, encoding="utf-8") as f:
            return f.read()
    except (FileNotFoundError, UnicodeDecodeError):
        return ""


def shown(base, path):
    try:
        return git("show", f"{base}:{path}")
    except subprocess.CalledProcessError:
        return ""


def metadata(*args):
    out = subprocess.run(["cargo", "metadata", "--format-version", "1", *args],
                         check=True, capture_output=True, text=True).stdout
    return json.loads(out)


def main(base):
    changed = changed_files(base)
    crates = members(metadata("--no-deps"))
    sources = {}
    for c in crates.values():
        for top, _, files in os.walk(c["dir"]):
            for f in files:
                if f.endswith(".rs"):
                    sources[os.path.join(top, f)] = read(os.path.join(top, f))
    model_crates = set(re.findall(r"-p (\S+)", read(MODEL_SCRIPT)))
    lock = None
    if "Cargo.lock" in changed:
        lock_set = lock_changes(shown(base, "Cargo.lock"), read("Cargo.lock"))
        lock = lock_affected(metadata("--all-features"), lock_set, crates) if lock_set else set()
    manifest = None
    if "Cargo.toml" in changed:
        manifest = manifest_affected(shown(base, "Cargo.toml"), read("Cargo.toml"), crates)
    for line in plan(changed, crates, sources, model_crates, lock, manifest):
        print(line)


if __name__ == "__main__":
    main(sys.argv[1])
