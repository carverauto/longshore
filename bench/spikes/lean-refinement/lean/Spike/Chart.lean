/-
Copyright 2026 Carver Automation Corporation.
Licensed under the Apache License, Version 2.0 (the "License").
SPDX-License-Identifier: Apache-2.0

The primary's chart: the structure the theorems are proved over, written
here by hand from the protocol (`add-vsr`, V4 and V6). It is the source:
`lake exe emit` generates the Rust `statechart!` declaration from it, so the
Rust dispatch runs this structure and nothing in it comes from Rust.
-/

namespace Chart

/-- The primary's modes: guarded commits from disks, fast from memory. -/
inductive State where
  | guarded
  | fast
  deriving DecidableEq, Repr

/-- What reaches the primary. -/
inductive Signal where
  | SUBMIT
  | PREPARE_OK
  | FLUSHED
  | PEER_MISSED
  | PEER_BACK
  deriving DecidableEq, Repr

/-- The questions the chart asks. -/
inductive Guard where
  | commits_on_disks
  | commits_in_memory
  | all_reachable
  deriving DecidableEq, Repr

/-- What the chart does. -/
inductive Action where
  | prepare
  | tally
  | commit_on_disks
  | commit_in_memory
  deriving DecidableEq, Repr

/-- The states in order: Rust numbers them so. -/
def State.all : List State := [.guarded, .fast]
/-- The signals in order: Rust numbers them so. -/
def Signal.all : List Signal := [.SUBMIT, .PREPARE_OK, .FLUSHED, .PEER_MISSED, .PEER_BACK]

def State.name : State → String
  | .guarded => "guarded" | .fast => "fast"
def Signal.name : Signal → String
  | .SUBMIT => "SUBMIT" | .PREPARE_OK => "PREPARE_OK" | .FLUSHED => "FLUSHED"
  | .PEER_MISSED => "PEER_MISSED" | .PEER_BACK => "PEER_BACK"
def Guard.name : Guard → String
  | .commits_on_disks => "commits_on_disks" | .commits_in_memory => "commits_in_memory"
  | .all_reachable => "all_reachable"
def Action.name : Action → String
  | .prepare => "prepare" | .tally => "tally"
  | .commit_on_disks => "commit_on_disks" | .commit_in_memory => "commit_in_memory"

theorem State.all_complete (s : State) : s ∈ State.all := by cases s <;> simp [State.all]
theorem Signal.all_complete (s : Signal) : s ∈ Signal.all := by cases s <;> simp [Signal.all]

/-- One outcome of a row: a branch of a choice, or a row's only outcome. -/
structure Branch where
  guard : Option Guard
  action : Option Action
  target : Option State

/-- What a state does with some signals: an action before its branches,
which are tried in order, the last with no guard. -/
structure Row where
  state : State
  signals : List Signal
  pre : Option Action
  branches : List Branch

/-- Where the machine starts. -/
def initial : State := .guarded

/-- The chart's rows. -/
def rows : List Row := [
  ⟨.guarded, [.SUBMIT], none, [⟨none, some .prepare, none⟩]⟩,
  ⟨.guarded, [.PREPARE_OK, .FLUSHED], some .tally,
    [⟨some .commits_on_disks, some .commit_on_disks, none⟩, ⟨none, none, none⟩]⟩,
  ⟨.guarded, [.PEER_BACK], none,
    [⟨some .all_reachable, none, some .fast⟩, ⟨none, none, none⟩]⟩,
  ⟨.fast, [.SUBMIT], none, [⟨none, some .prepare, none⟩]⟩,
  ⟨.fast, [.PREPARE_OK, .FLUSHED], some .tally,
    [⟨some .commits_in_memory, some .commit_in_memory, none⟩, ⟨none, none, none⟩]⟩,
  ⟨.fast, [.PEER_MISSED], none, [⟨none, none, some .guarded⟩]⟩
]

/-- A row is a choice, declared with braces in Rust, unless it is one
unguarded outcome with no action before it. -/
def Row.isChoice (r : Row) : Bool :=
  match r.pre, r.branches with
  | none, [⟨none, _, _⟩] => false
  | _, _ => true

/-- A branch's name as Rust's `GRAPH.label` prints it: `state.SIGNAL`, and
`[guard]` or `[else]` for a branch of a choice. -/
def label (r : Row) (b : Branch) : String :=
  let base := r.state.name ++ "." ++ (r.signals.head?.map Signal.name).getD ""
  if r.isChoice then
    base ++ "[" ++ (b.guard.map Guard.name).getD "else" ++ "]"
  else base

end Chart
