/-
Copyright 2026 Carver Automation Corporation.
Licensed under the Apache License, Version 2.0 (the "License").
SPDX-License-Identifier: Apache-2.0

`lake exe replay <trace>`: every step the Rust machine took, judged by the
model. From the leaf and abstract state before and the event, the model must
take the branch Rust took, by its label, and reach the leaf and abstract
state Rust reached; or handle nothing where Rust handled nothing.

A trace line: leaf, the seven fields of `Model.S`, the event (signal, who,
op, flushed, reachable), the label Rust took or `-`, the leaf after, the
seven fields after.
-/
import Spike

open Chart Model

def indexIn {α : Type} [DecidableEq α] (x : α) : List α → Nat
  | [] => 0
  | y :: ys => if x = y then 0 else indexIn x ys + 1

def field (t : Array String) (i : Nat) : Except String Nat :=
  match t[i]? >>= String.toNat? with
  | some n => .ok n
  | none => .error s!"field {i} is not a number"

def state (t : Array String) (i : Nat) : Except String S := do
  return ⟨← field t i, ← field t (i + 1), ← field t (i + 2), ← field t (i + 3),
    ← field t (i + 4), ← field t (i + 5), ← field t (i + 6)⟩

def checkLine (line : String) : Except String Unit := do
  let t := ((line.splitOn " ").filter (· ≠ "")).toArray
  if t.size ≠ 22 then throw s!"{t.size} fields, not 22"
  let some leaf := State.all[← field t 0]? | throw "no such state"
  let s ← state t 1
  let some sig := Signal.all[← field t 8]? | throw "no such signal"
  let e : Ev := ⟨sig, ← field t 9, ← field t 10, ← field t 11, ← field t 12⟩
  let taken := t[13]!
  let leaf' ← field t 14
  let s' ← state t 15
  match step leaf s e with
  | none =>
    if taken ≠ "-" then throw s!"MISMATCH: Rust took {taken}; the model handles nothing"
  | some (r, b, l, m) =>
    let lbl := label r b
    if taken ≠ lbl then throw s!"MISMATCH: Rust took {taken}; the model takes {lbl}"
    if leaf' ≠ indexIn l State.all then
      throw s!"MISMATCH at {lbl}: Rust is in state {leaf'}; the model in {l.name}"
    if s' ≠ m then
      throw s!"MISMATCH at {lbl}: Rust reached {repr s'}; the model reaches {repr m}"

def main (args : List String) : IO UInt32 := do
  let some path := args.head? | do IO.eprintln "usage: replay <trace>"; return 2
  let lines ← IO.FS.lines path
  let mut checked := 0
  let mut bad := 0
  for line in lines do
    if line.isEmpty then continue
    checked := checked + 1
    match checkLine line with
    | .ok () => pure ()
    | .error msg =>
      bad := bad + 1
      if bad ≤ 5 then IO.println s!"{msg}\n  line {checked}: {line}"
  IO.println s!"checked {checked} steps against the Lean model: {bad} mismatches"
  return if bad = 0 then 0 else 1
