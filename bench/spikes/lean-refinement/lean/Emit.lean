/-
Copyright 2026 Carver Automation Corporation.
Licensed under the Apache License, Version 2.0 (the "License").
SPDX-License-Identifier: Apache-2.0

`lake exe emit`: the Lean chart as Rust, the `signals!` and `statechart!`
declarations the Rust machine dispatches. The output is committed as
`rust/src/chart.rs`; a Rust test holds it to what this prints.
-/
import Spike

open Chart

def opt (pre : String) : Option String → String
  | some n => pre ++ n
  | none => ""

def target (b : Branch) : String := opt " -> " (b.target.map State.name)
def action (a : Option Action) : String := opt " / " (a.map Action.name)

def rowText (r : Row) : String :=
  let sigs := ", ".intercalate (r.signals.map Signal.name)
  if r.isChoice then
    let branch (b : Branch) : String :=
      "            [" ++ (b.guard.map Guard.name).getD "else" ++ "]" ++ target b ++ action b.action ++ ";\n"
    "        " ++ sigs ++ action r.pre ++ " {\n" ++
      String.join (r.branches.map branch) ++ "        }\n"
  else
    match r.branches with
    | [b] => "        " ++ sigs ++ target b ++ action b.action ++ ";\n"
    | _ => ""

def stateText (st : State) : String :=
  "    state " ++ st.name ++ " {\n" ++
    String.join ((rows.filter (·.state = st)).map rowText) ++ "    }\n"

def rust : String :=
  "// Copyright 2026 Carver Automation Corporation.\n//\n" ++
  "// Licensed under the Apache License, Version 2.0 (the \"License\").\n" ++
  "// SPDX-License-Identifier: Apache-2.0\n\n" ++
  "//! Generated from `lean/Spike/Chart.lean` by `lake exe emit`; do not edit.\n" ++
  "//! The Lean chart is the source: the theorems of `lean/Spike/Proofs.lean`\n" ++
  "//! are proved over it, and this is the structure the Rust machine runs.\n\n" ++
  "use crate::primary::{Core, Ev};\n" ++
  "use longshore_statechart::{signals, statechart};\n\n" ++
  "signals! {\n    /// The chart's signals, in the Lean chart's order.\n    pub enum Sig { " ++
  ", ".intercalate (Signal.all.map Signal.name) ++ " }\n}\n\n" ++
  "statechart! {\n    machine Primary, context Core, event Ev, signal Sig;\n" ++
  "    initial -> " ++ initial.name ++ ";\n\n" ++
  "\n".intercalate (State.all.map stateText) ++ "}\n"

def main : IO Unit := IO.print rust
