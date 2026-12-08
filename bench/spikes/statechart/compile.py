#!/usr/bin/env python3
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0

"""How long a `statechart!` declaration takes to compile (`add-statechart`,
task 4.2).

Generates a crate that declares one machine of a given number of states,
three levels deep, each state with an entry action, four signals of its
own (two transitions, an internal one, and a choice of two guards and an
`[else]`) and, where it has substates, an initial transition; builds its
dependency once; then times the crate alone, five builds each of `cargo
check`, `cargo build` and `cargo build --release`, and prints the median.

    bench/spikes/statechart/compile.py <states> [<directory>]

The directory defaults to target/tmp/statechart_compile under the
workspace; nothing is written elsewhere.
"""

import os
import pathlib
import statistics
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parents[3]


def declaration(states):
    """The machine: its text, and how many rows it has."""
    # In tens: a top state, three states under it, and two under each of
    # those, each after its parent and before the next that is not below it.
    under = [None, 0, 1, 1, 0, 4, 4, 0, 7, 7]
    parent = []
    for s in range(states):
        up = under[s % 10]
        parent.append(None if up is None else s - s % 10 + up)
    text = ["    initial -> s0;"]
    rows = 1
    for s in range(states):
        kids = [k for k in range(states) if parent[k] == s]
        above = f" : s{parent[s]}" if parent[s] is not None else ""
        text.append(f"    state s{s}{above} {{")
        text.append("        entry / enter;")
        rows += 2
        if kids:
            text.append(f"        initial -> s{kids[0]};")
            rows += 1
        nxt, far = (s + 1) % states, (s * 7 + 3) % states
        text.append(f"        A{s % 4} -> s{nxt} / act;")
        text.append(f"        B{s % 4} -> s{far};")
        text.append(f"        C{s % 4} / act;")
        text.append(f"        D{s % 4} {{ [odd] -> s{far} / act; [big] / act; [else]; }}")
        text.append("    }")
        rows += 7
    return "\n".join(text), rows


def crate(directory, states):
    body, rows = declaration(states)
    signals = ", ".join(f"{letter}{n}" for letter in "ABCD" for n in range(4))
    (directory / "src").mkdir(parents=True, exist_ok=True)
    (directory / "Cargo.toml").write_text(
        '[package]\nname = "chart_compile"\nversion = "0.0.0"\nedition = "2021"\n'
        "publish = false\n\n[workspace]\n\n[dependencies]\n"
        f"longshore_statechart = {{ path = '{ROOT / 'crates/longshore_statechart'}' }}\n"
    )
    (directory / "src/lib.rs").write_text(
        f"""//! A generated machine of {states} states and {rows} rows.
use longshore_statechart::{{signals, statechart, Event}};

signals! {{
    /// The signals.
    pub enum Sig {{ {signals} }}
}}

/// An event: its signal and a number.
pub struct Ev(pub Sig, pub u32);

impl Event for Ev {{
    type Signal = Sig;
    fn signal(&self) -> Sig {{
        self.0
    }}
}}

/// The context: a sum.
pub struct Cx(pub u64);

impl Cx {{
    fn enter(&mut self) {{
        self.0 += 1;
    }}
    fn act(&mut self, ev: &Ev) {{
        self.0 += u64::from(ev.1);
    }}
    fn odd(&self, ev: &Ev) -> bool {{
        ev.1 % 2 == 1
    }}
    fn big(&self, ev: &Ev) -> bool {{
        ev.1 > 100
    }}
}}

statechart! {{
    machine M, context Cx, event Ev, signal Sig;
{body}
}}
"""
    )
    return rows


def timed(directory, args):
    """The median of five builds of the crate alone."""
    cargo = ["cargo", *args, "--offline", "--quiet", "--manifest-path", str(directory / "Cargo.toml")]
    # Without the incremental cache: a file touched and not changed would
    # be taken from it whole.
    env = {**os.environ, "CARGO_INCREMENTAL": "0"}
    subprocess.run(cargo, check=True, env=env)
    took = []
    for _ in range(5):
        (directory / "src/lib.rs").touch()
        start = time.monotonic()
        subprocess.run(cargo, check=True, env=env)
        took.append(time.monotonic() - start)
    return statistics.median(took)


def main():
    states = int(sys.argv[1])
    default = ROOT / "target/tmp/statechart_compile" / f"s{states}"
    directory = pathlib.Path(sys.argv[2]) if len(sys.argv) > 2 else default
    rows = crate(directory, states)
    print(f"{states} states, {rows} rows:", end="", flush=True)
    for name, args in [("check", ["check"]), ("build", ["build"]), ("release", ["build", "--release"])]:
        print(f"  {name} {timed(directory, args):.2f} s", end="", flush=True)
    print()


if __name__ == "__main__":
    main()
