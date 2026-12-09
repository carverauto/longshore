/-
Copyright 2026 Carver Automation Corporation.
Licensed under the Apache License, Version 2.0 (the "License").
SPDX-License-Identifier: Apache-2.0

The model: what the primary knows, the meaning of each guard and action of
the chart, and one event's step as an interpreter of the chart's rows, with
the statechart's semantics: the first row of the leaf that names the signal
handles it; its action before the branches runs first; the branches are
tried in order and the unguarded one takes what none did.
-/
import Spike.Chart

namespace Model

open Chart

/-- What the primary decides on, in a group of three (`f = 1`). -/
structure S where
  prepared : Nat
  ownFlushed : Nat
  acked0 : Nat
  acked1 : Nat
  flushed0 : Nat
  flushed1 : Nat
  committed : Nat
  deriving DecidableEq, Repr

def S.init : S := ⟨0, 0, 0, 0, 0, 0, 0⟩

/-- One event: its signal and what it carries. -/
structure Ev where
  sig : Signal
  who : Nat
  op : Nat
  fl : Nat
  reach : Nat

/-- The median of three: the highest value two of the three reach. -/
def median (a b c : Nat) : Nat := max (min a b) (min (max a b) c)

/-- The highest op two of the three replicas hold in memory. -/
def inMemory (s : S) : Nat := median s.prepared s.acked0 s.acked1
/-- The highest op two of the three replicas hold on disk. -/
def onDisks (s : S) : Nat := median s.ownFlushed s.flushed0 s.flushed1

def guard : Guard → S → Ev → Bool
  | .commits_on_disks, s, _ => decide (s.committed < onDisks s)
  | .commits_in_memory, s, _ => decide (s.committed < inMemory s)
  | .all_reachable, _, e => decide (3 ≤ e.reach)

/-- A backup's report: no op beyond what was prepared, no flush beyond the
op reported; each row only rises (V4). -/
def report (s : S) (e : Ev) : S :=
  let op := min e.op s.prepared
  let fl := min e.fl op
  if e.who = 0 then { s with acked0 := max s.acked0 op, flushed0 := max s.flushed0 fl }
  else if e.who = 1 then { s with acked1 := max s.acked1 op, flushed1 := max s.flushed1 fl }
  else s

def act : Action → S → Ev → S
  | .prepare, s, _ => { s with prepared := s.prepared + 1 }
  | .tally, s, e =>
    match e.sig with
    | .PREPARE_OK => report s e
    | .FLUSHED => { s with ownFlushed := max s.ownFlushed (min e.op s.prepared) }
    | _ => s
  | .commit_on_disks, s, _ => { s with committed := onDisks s }
  | .commit_in_memory, s, _ => { s with committed := inMemory s }

def runAct : Option Action → S → Ev → S
  | some a, s, e => act a s e
  | none, s, _ => s

/-- The first row of state `st` naming signal `sig`. -/
def findRow (st : State) (sig : Signal) : List Row → Option Row
  | [] => none
  | r :: rs => if r.state = st ∧ sig ∈ r.signals then some r else findRow st sig rs

/-- The first branch whose guard holds, or the unguarded one. -/
def pick (s : S) (e : Ev) : List Branch → Option Branch
  | [] => none
  | b :: bs =>
    match b.guard with
    | none => some b
    | some g => if guard g s e then some b else pick s e bs

/-- One event: the row and branch taken, the leaf after and the state
after; `none` if no row handles the signal. -/
def step (leaf : State) (s : S) (e : Ev) : Option (Row × Branch × State × S) :=
  match findRow leaf e.sig rows with
  | none => none
  | some r =>
    let s1 := runAct r.pre s e
    match pick s1 e r.branches with
    | none => none
    | some b => some (r, b, b.target.getD leaf, runAct b.action s1 e)

end Model
