/-
Copyright 2026 Carver Automation Corporation.
Licensed under the Apache License, Version 2.0 (the "License").
SPDX-License-Identifier: Apache-2.0

What holds of every run of the model, with no bound on its length or on the
ops: everything committed is held by two of the three replicas (`f + 1`),
the commit number never falls, and a commit made in guarded mode is on two
of the three disks (V6).

The chart's own rules (every commit sits under its guard; guarded mode never
commits from memory) are proved of `Chart.rows` by `decide`, and the step
theorems rest on them, not on the rows one by one.
-/
import Spike.Model

namespace Proofs

open Chart Model

/-! ## The median -/

/-- The median is reached by two of the three. -/
theorem two_reach_median {x a b c : Nat} (h : x ≤ median a b c) :
    (x ≤ a ∧ x ≤ b) ∨ (x ≤ a ∧ x ≤ c) ∨ (x ≤ b ∧ x ≤ c) := by
  unfold median at h
  omega

theorem median_mono {a b c a' b' c' : Nat} (ha : a ≤ a') (hb : b ≤ b') (hc : c ≤ c') :
    median a b c ≤ median a' b' c' := by
  unfold median
  omega

/-! ## The chart's rules, proved of its rows -/

/-- The only action before a choice is the tally. -/
theorem pre_is_tally : ∀ r ∈ rows, r.pre = none ∨ r.pre = some .tally := by decide

/-- Every commit sits under the guard that says it rises. -/
theorem commits_are_guarded : ∀ r ∈ rows, ∀ b ∈ r.branches,
    (b.action = some .commit_on_disks → b.guard = some .commits_on_disks) ∧
    (b.action = some .commit_in_memory → b.guard = some .commits_in_memory) := by decide

/-- Guarded mode never commits from memory. -/
theorem guarded_never_commits_in_memory : ∀ r ∈ rows, r.state = .guarded →
    ∀ b ∈ r.branches, b.action ≠ some .commit_in_memory := by decide

/-! ## The interpreter -/

theorem findRow_some {st : State} {sig : Signal} :
    ∀ {rs : List Row} {r : Row}, findRow st sig rs = some r → r ∈ rs ∧ r.state = st
  | [], _, h => by simp [findRow] at h
  | x :: xs, r, h => by
    unfold findRow at h
    split at h
    · rename_i hc
      cases h
      exact ⟨List.mem_cons_self .., hc.1⟩
    · have ⟨hm, hs⟩ := findRow_some h
      exact ⟨List.mem_cons_of_mem _ hm, hs⟩

theorem pick_some {s : S} {e : Ev} :
    ∀ {bs : List Branch} {b : Branch}, pick s e bs = some b →
      b ∈ bs ∧ ∀ g, b.guard = some g → guard g s e = true
  | [], _, h => by simp [pick] at h
  | x :: xs, b, h => by
    unfold pick at h
    split at h
    · rename_i hg
      cases h
      exact ⟨List.mem_cons_self .., fun g h' => by simp [hg] at h'⟩
    · rename_i g hg
      split at h
      · rename_i hgt
        cases h
        exact ⟨List.mem_cons_self .., fun g' h' => by rw [hg] at h'; cases h'; exact hgt⟩
      · have ⟨hm, hgs⟩ := pick_some h
        exact ⟨List.mem_cons_of_mem _ hm, hgs⟩

/-! ## What every reachable state keeps -/

/-- The order of the positions. -/
def Ordered (s : S) : Prop :=
  s.ownFlushed ≤ s.prepared ∧ s.acked0 ≤ s.prepared ∧ s.acked1 ≤ s.prepared ∧
  s.flushed0 ≤ s.acked0 ∧ s.flushed1 ≤ s.acked1

def Inv (s : S) : Prop := s.committed ≤ inMemory s ∧ Ordered s

theorem inv_init : Inv S.init := by
  simp [Inv, Ordered, S.init, inMemory, median]

/-- What is on two disks is in two memories, positions being ordered. -/
theorem onDisks_le_inMemory {s : S} (h : Ordered s) : onDisks s ≤ inMemory s := by
  obtain ⟨ho, _, _, h0, h1⟩ := h
  exact median_mono ho h0 h1

/-- An action that commits nothing leaves the commit number alone. -/
theorem quiet_committed (a : Action) (s : S) (e : Ev)
    (hd : a ≠ .commit_on_disks) (hm : a ≠ .commit_in_memory) :
    (act a s e).committed = s.committed := by
  cases a with
  | prepare => rfl
  | tally =>
    obtain ⟨sig, who, op, fl, reach⟩ := e
    cases sig <;> simp only [act]
    case PREPARE_OK =>
      unfold report
      dsimp only
      split
      · rfl
      · split <;> rfl
  | commit_on_disks => exact absurd rfl hd
  | commit_in_memory => exact absurd rfl hm

/-- An action that commits nothing keeps the order, does not lower what two
replicas hold, and leaves the commit number alone. -/
theorem quiet_act (a : Action) (s : S) (e : Ev) (h : Ordered s)
    (hd : a ≠ .commit_on_disks) (hm : a ≠ .commit_in_memory) :
    Ordered (act a s e) ∧ inMemory s ≤ inMemory (act a s e) ∧
      (act a s e).committed = s.committed := by
  obtain ⟨ho, ha0, ha1, hf0, hf1⟩ := h
  cases a with
  | prepare =>
    simp only [act, Ordered, inMemory]
    exact ⟨⟨by omega, by omega, by omega, hf0, hf1⟩,
      median_mono (by omega) (by omega) (by omega), by simp⟩
  | tally =>
    obtain ⟨sig, who, op, fl, reach⟩ := e
    cases sig <;> simp only [act]
    case PREPARE_OK =>
      unfold report
      dsimp only
      split
      · simp only [Ordered, inMemory]
        exact ⟨⟨by omega, by omega, by omega, by omega, by omega⟩,
          median_mono (by omega) (by omega) (by omega), by simp⟩
      · split
        · simp only [Ordered, inMemory]
          exact ⟨⟨by omega, by omega, by omega, by omega, by omega⟩,
            median_mono (by omega) (by omega) (by omega), by simp⟩
        · exact ⟨⟨ho, ha0, ha1, hf0, hf1⟩, Nat.le_refl _, by simp⟩
    case FLUSHED =>
      simp only [Ordered, inMemory]
      exact ⟨⟨by omega, ha0, ha1, hf0, hf1⟩, Nat.le_refl _, by simp⟩
    all_goals exact ⟨⟨ho, ha0, ha1, hf0, hf1⟩, Nat.le_refl _, by simp⟩
  | commit_on_disks => exact absurd rfl hd
  | commit_in_memory => exact absurd rfl hm

/-- What a branch's action does, given that its guard held. -/
theorem branch_act {b : Branch} {s : S} {e : Ev} (h : Inv s)
    (hrules : (b.action = some .commit_on_disks → b.guard = some .commits_on_disks) ∧
      (b.action = some .commit_in_memory → b.guard = some .commits_in_memory))
    (hg : ∀ g, b.guard = some g → guard g s e = true) :
    let s' := runAct b.action s e
    Inv s' ∧ s.committed ≤ s'.committed := by
  obtain ⟨hc, hord⟩ := h
  match ha : b.action with
  | none => exact ⟨⟨hc, hord⟩, Nat.le_refl _⟩
  | some .commit_on_disks =>
    have hgt := hg _ (hrules.1 ha)
    simp only [Model.guard, decide_eq_true_eq] at hgt
    simp only [runAct, act, Inv]
    refine ⟨⟨?_, hord⟩, Nat.le_of_lt hgt⟩
    exact onDisks_le_inMemory hord
  | some .commit_in_memory =>
    have hgt := hg _ (hrules.2 ha)
    simp only [Model.guard, decide_eq_true_eq] at hgt
    simp only [runAct, act, Inv]
    exact ⟨⟨Nat.le_refl _, hord⟩, Nat.le_of_lt hgt⟩
  | some .prepare =>
    have ⟨ho', hm', hc'⟩ := quiet_act .prepare s e hord (by decide) (by decide)
    simp only [runAct]
    exact ⟨⟨by rw [hc']; exact Nat.le_trans hc hm', ho'⟩, by rw [hc']; exact Nat.le_refl _⟩
  | some .tally =>
    have ⟨ho', hm', hc'⟩ := quiet_act .tally s e hord (by decide) (by decide)
    simp only [runAct]
    exact ⟨⟨by rw [hc']; exact Nat.le_trans hc hm', ho'⟩, by rw [hc']; exact Nat.le_refl _⟩

/-- The action before the branches is the tally or nothing: it keeps the
invariant and the commit number. -/
theorem pre_keeps {r : Row} (hmem : r ∈ rows) {s : S} (e : Ev) (h : Inv s) :
    Inv (runAct r.pre s e) ∧ (runAct r.pre s e).committed = s.committed := by
  rcases pre_is_tally r hmem with hp | hp <;> rw [hp]
  · exact ⟨h, rfl⟩
  · have ⟨ho', hm', hc'⟩ := quiet_act .tally s e h.2 (by decide) (by decide)
    simp only [runAct]
    exact ⟨⟨by rw [hc']; exact Nat.le_trans h.1 hm', ho'⟩, hc'⟩

/-- A step that took row `r` and branch `b`: what it is made of. -/
theorem step_some {leaf leaf' : State} {s s' : S} {e : Ev} {r : Row} {b : Branch}
    (hs : step leaf s e = some (r, b, leaf', s')) :
    r ∈ rows ∧ r.state = leaf ∧ b ∈ r.branches ∧
      (∀ g, b.guard = some g → Model.guard g (runAct r.pre s e) e = true) ∧
      s' = runAct b.action (runAct r.pre s e) e := by
  unfold step at hs
  cases hr : findRow leaf e.sig rows with
  | none => simp [hr] at hs
  | some r0 =>
    rw [hr] at hs
    dsimp only at hs
    cases hb : pick (runAct r0.pre s e) e r0.branches with
    | none => simp [hb] at hs
    | some b0 =>
      rw [hb] at hs
      simp only [Option.some.injEq, Prod.mk.injEq] at hs
      obtain ⟨rfl, rfl, -, rfl⟩ := hs
      have ⟨hmem, hst⟩ := findRow_some hr
      have ⟨hbm, hg⟩ := pick_some hb
      exact ⟨hmem, hst, hbm, hg, rfl⟩

/-- One step keeps the invariant and never lowers the commit number. -/
theorem step_keeps {leaf leaf' : State} {s s' : S} {e : Ev} {r : Row} {b : Branch}
    (h : Inv s) (hs : step leaf s e = some (r, b, leaf', s')) :
    Inv s' ∧ s.committed ≤ s'.committed := by
  obtain ⟨hmem, _, hbm, hg, rfl⟩ := step_some hs
  have ⟨h1, hc1⟩ := pre_keeps hmem e h
  have h2 := branch_act h1 (commits_are_guarded r hmem b hbm) hg
  exact ⟨h2.1, hc1 ▸ h2.2⟩

/-- A commit made in guarded mode is on two of the three disks. -/
theorem guarded_commit_on_disks {leaf' : State} {s s' : S} {e : Ev} {r : Row} {b : Branch}
    (h : Inv s) (hs : step .guarded s e = some (r, b, leaf', s'))
    (hrise : s.committed < s'.committed) : s'.committed ≤ onDisks s' := by
  obtain ⟨hmem, hst, hbm, _, rfl⟩ := step_some hs
  have hnm := guarded_never_commits_in_memory r hmem hst b hbm
  have hc1 := (pre_keeps hmem e h).2
  generalize runAct r.pre s e = s1 at hc1 hrise ⊢
  match ha : b.action with
  | some .commit_on_disks => simp [runAct, act, onDisks]
  | some .commit_in_memory => exact absurd ha hnm
  | none => simp only [ha, runAct] at hrise; omega
  | some .prepare =>
    have := quiet_committed .prepare s1 e (by decide) (by decide)
    simp only [ha, runAct] at hrise
    omega
  | some .tally =>
    have := quiet_committed .tally s1 e (by decide) (by decide)
    simp only [ha, runAct] at hrise
    omega

/-! ## Every run -/

/-- The states the model can reach from its start. -/
inductive Reach : State → S → Prop
  | init : Reach Chart.initial S.init
  | step {l l' : State} {s s' : S} {e : Ev} {r : Row} {b : Branch} :
      Reach l s → Model.step l s e = some (r, b, l', s') → Reach l' s'

theorem reach_inv {l : State} {s : S} (h : Reach l s) : Inv s := by
  induction h with
  | init => exact inv_init
  | step _ hs ih => exact (step_keeps ih hs).1

/-- Everything committed, on every run, is held by two of the three. -/
theorem committed_held_by_two {l : State} {s : S} (h : Reach l s) :
    (s.committed ≤ s.prepared ∧ s.committed ≤ s.acked0) ∨
    (s.committed ≤ s.prepared ∧ s.committed ≤ s.acked1) ∨
    (s.committed ≤ s.acked0 ∧ s.committed ≤ s.acked1) :=
  two_reach_median (reach_inv h).1

end Proofs
