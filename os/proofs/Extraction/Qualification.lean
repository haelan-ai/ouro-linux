-- SPDX-License-Identifier: MPL-2.0
import Verdict
import Blocks
import Lanes
import Schedule
import Reuse
import Bounds

open Aeneas Aeneas.Std verdict

namespace Qualification

theorem largeError (same native reference : Bool) :
    assess false same native reference = .ok .Reject := by
  cases same <;> cases native <;> cases reference <;> rfl

theorem tiesRequireBoth (bounded same native reference : Bool) :
    assess bounded same native reference = .ok .NearTie ↔
      bounded = true ∧ same = false ∧ native = true ∧ reference = true := by
  cases bounded <;> cases same <;> cases native <;> cases reference <;> simp [assess]

theorem agreement (bounded same native reference : Bool) :
    assess bounded same native reference = .ok .Agree ↔ bounded = true ∧ same = true := by
  cases bounded <;> cases same <;> cases native <;> cases reference <;> simp [assess]

theorem missing (n k : Usize) (v : Verdict) (h : k ≠ n) :
    finish n k v = .ok .Reject := by
  simp [finish, h]

theorem empty (k : Usize) (v : Verdict) : finish 0#usize k v = .ok .Reject := by
  simp [finish]

theorem complete (n : Usize) (v : Verdict) (h : n ≠ 0#usize) :
    finish n n v = .ok v := by
  simp [finish, h]

theorem exactReplay (v : Verdict) (zero : Bool) (ties : Usize) :
    verdict.exact v zero ties = .ok .Agree ↔
      v = .Agree ∧ zero = true ∧ ties = 0#usize := by
  cases v <;> cases zero <;> by_cases h : ties = 0#usize <;> simp [verdict.exact, h]

theorem byteRange (a b i j : Usize) :
    verdict.contains a b i j = .ok true ↔ a ≤ i ∧ i < j ∧ j ≤ b := by
  simp [verdict.contains]
  split <;> simp_all
  split <;> simp_all

theorem permanent (v : Verdict) :
    combine .Reject v = .ok .Reject ∧ combine v .Reject = .ok .Reject := by
  cases v <;> constructor <;> rfl

theorem regroup (a b c : Verdict) :
    (combine a b >>= fun ab => combine ab c) = (combine b c >>= fun bc => combine a bc) := by
  cases a <;> cases b <;> cases c <;> simp [combine]

theorem replaced (n cpu gpu : Usize) (l r : Verdict) :
    paired false n cpu gpu l r = .ok .Reject := by rfl

theorem bothRequired (same : Bool) (n cpu gpu : Usize) (l r : Verdict)
    (gap : n = 0#usize ∨ cpu ≠ n ∨ gpu ≠ n) :
    paired same n cpu gpu l r = .ok .Reject := by
  cases same
  · rfl
  by_cases zero : n = 0#usize
  · subst n
    simp [paired, empty, combine]
  by_cases first : cpu = n <;> by_cases second : gpu = n
  · simp [zero, first, second] at gap
  · subst cpu
    simp [paired, complete n l zero, missing n gpu r second, (permanent l).2]
  · subst gpu
    simp [paired, missing n cpu l first, complete n r zero, (permanent r).1]
  · simp [paired, missing n cpu l first, missing n gpu r second, combine]

theorem pairComplete (n : Usize) (l r : Verdict) (h : n ≠ 0#usize) :
    paired true n n n l r = combine l r := by
  simp [paired, complete n l h, complete n r h]

theorem blockCounts (seen width budget : Usize) (h : 0 < width.val) :
    ∃ complete keep : Usize, blocks.counts seen width budget = .ok (complete, keep) ∧
      complete.val = seen.val / width.val ∧ keep.val = min (budget.val / width.val) complete.val := by
  obtain ⟨whole, hw, wholeVal⟩ := UScalar.div_spec seen (y := width) (Nat.ne_of_gt h)
  obtain ⟨allowed, ha, allowedVal⟩ := UScalar.div_spec budget (y := width) (Nat.ne_of_gt h)
  by_cases hl : allowed.val < whole.val
  · refine ⟨whole, allowed, ?_, wholeVal, ?_⟩
    · simp [blocks.counts, hw, ha, hl]
    · rw [← allowedVal, min_eq_left (Nat.le_of_lt hl)]
  · refine ⟨whole, whole, ?_, wholeVal, ?_⟩
    · simp [blocks.counts, hw, ha, hl]
    · rw [← allowedVal, min_eq_right (Nat.le_of_not_lt hl)]

-- Even the last cell of a complete block lies inside the prefix.
-- The next block is incomplete. Selection cannot overrun the token budget.
theorem sparseBounds (seen width budget : Usize) (h : 0 < width.val) :
    ∃ complete keep : Usize, blocks.counts seen width budget = .ok (complete, keep) ∧
      complete.val * width.val ≤ seen.val ∧ seen.val < (complete.val + 1) * width.val ∧
      keep.val ≤ complete.val ∧ keep.val * width.val ≤ budget.val := by
  obtain ⟨c, k, result, hc, hk⟩ := blockCounts seen width budget h
  refine ⟨c, k, result, ?_, ?_, ?_, ?_⟩
  · rw [hc]
    exact Nat.div_mul_le_self _ _
  · rw [hc, Nat.mul_comm]
    exact Nat.lt_mul_div_succ _ h
  · rw [hk]
    exact min_le_right _ _
  · rw [hk]
    exact Nat.le_trans (Nat.mul_le_mul_right _ (min_le_left _ _)) (Nat.div_mul_le_self _ _)

private theorem remainder (x y : Usize) (hy : y.val ≠ 0) :
    ∃ r : Usize, x % y = Result.ok r ∧ r.val = x.val % y.val := by
  have bound := UScalar.rem_spec x (y := y) hy
  refine ⟨⟨BitVec.umod x.bv y.bv⟩, ?_, ?_⟩
  · simp [HMod.hMod, UScalar.rem, hy]
  · simpa [HMod.hMod, UScalar.rem, hy] using bound

-- The very functions called by ordered_q8, including the fact that
-- neither machine division nor remainder can fail on these inputs.
theorem groupIndex (i : Usize) :
    ∃ g : Usize, lanes.group i = .ok g ∧ g.val = (i.val / 4) % 4 ∧ g.val < 4 := by
  obtain ⟨q, hq, qval⟩ := UScalar.div_spec i (y := 4#usize) (by decide)
  obtain ⟨g, hg, gval⟩ := remainder q 4#usize (by decide)
  refine ⟨g, ?_, ?_, ?_⟩
  · simp [lanes.group, hq, hg]
  · change q.val = i.val / 4 at qval
    change g.val = q.val % 4 at gval
    rw [gval, qval]
  · change g.val = q.val % 4 at gval
    omega

theorem independentBanks (i j : Usize) (next : j.val = i.val + 1) :
    ∃ a b : Usize, lanes.bank i = .ok a ∧ lanes.bank j = .ok b ∧
      a.val < 2 ∧ b.val < 2 ∧ a.val ≠ b.val := by
  obtain ⟨a, ha, av⟩ := remainder i 2#usize (by decide)
  obtain ⟨b, hb, bv⟩ := remainder j 2#usize (by decide)
  change a.val = i.val % 2 at av
  change b.val = j.val % 2 at bv
  exact ⟨a, b, by simpa [lanes.bank] using ha, by simpa [lanes.bank] using hb, by omega, by omega, by omega⟩

-- The bound is on rows in a launch. A partial final batch advances
-- by exactly the number present, and a nonempty input cannot stall.
theorem portion (remaining : Usize) :
    ∃ take : Usize, schedule.portion remaining = .ok take ∧
      take.val = min remaining.val 64 ∧
      (0 < remaining.val → remaining.val - take.val < remaining.val) := by
  by_cases h : remaining < 64#usize
  · refine ⟨remaining, by simp [schedule.portion, h], ?_, ?_⟩
    · change remaining.val < 64 at h
      omega
    · omega
  · refine ⟨64#usize, by simp [schedule.portion, h], ?_, ?_⟩
    · change ¬remaining.val < 64 at h
      change 64 = min remaining.val 64
      omega
    · change 0 < remaining.val → remaining.val - 64 < remaining.val
      omega

-- Every dispatched slot maps back to a real input row and one rank.
-- The identity also implies that distinct slots cannot alias a pair.
theorem expertSlot (slot width : Usize) (rows : Nat) (hw : 0 < width.val)
    (hs : slot.val < rows * width.val) :
    ∃ token rank : Usize, schedule.owner slot width = .ok (token, rank) ∧
      token.val < rows ∧ rank.val < width.val ∧
      slot.val = token.val * width.val + rank.val := by
  obtain ⟨q, hq, qval⟩ := UScalar.div_spec slot (y := width) (Nat.ne_of_gt hw)
  obtain ⟨r, hr, rval⟩ := remainder slot width (Nat.ne_of_gt hw)
  refine ⟨q, r, ?_, ?_, ?_, ?_⟩
  · simp [schedule.owner, hq, hr]
  · rw [qval]
    exact (Nat.div_lt_iff_lt_mul hw).mpr hs
  · rw [rval]
    exact Nat.mod_lt _ hw
  · rw [qval, rval, Nat.mul_comm, Nat.div_add_mod]

theorem reuseOnly (fresh caller framed tokens : Bool) :
    schedule.reuse fresh caller framed tokens = .ok true ↔
      fresh = true ∧ caller = true ∧ framed = true ∧ tokens = true := by
  cases fresh <;> cases caller <;> cases framed <;> cases tokens <;> simp [schedule.reuse]

-- The specification uses unbounded addition. The extracted program
-- checks remaining capacity by subtraction before forming any sum.
def admits (start len capacity top : Usize) : Prop :=
  len ≠ 0#usize ∧ len.val ≤ 64 ∧ top ≠ 0#usize ∧ start.val + len.val ≤ capacity.val

private theorem difference (x y : Usize) (h : y.val ≤ x.val) :
    ∃ z : Usize, x - y = Result.ok z ∧ z.val = x.val - y.val := by
  have sub := UScalar.sub_spec (x := x) (y := y) h
  cases hz : (x - y : Result Usize) <;> rw [hz] at sub <;> simp at sub
  exact ⟨_, rfl, sub.1⟩

private theorem sum (x y : Usize) (h : x.val + y.val ≤ UScalar.max .Usize) :
    ∃ z : Usize, x + y = Result.ok z ∧ z.val = x.val + y.val := by
  have add := UScalar.add_spec (x := x) (y := y) h
  cases hz : (x + y : Result Usize) <;> rw [hz] at add <;> simp at add
  exact ⟨_, rfl, add⟩

private theorem product (x y : Usize) (h : x.val * y.val ≤ UScalar.max .Usize) :
    ∃ z : Usize, x * y = Result.ok z ∧ z.val = x.val * y.val := by
  have mul := UScalar.mul_spec (x := x) (y := y) h
  cases hz : (x * y : Result Usize) <;> rw [hz] at mul <;> simp at mul
  exact ⟨_, rfl, mul⟩

-- Every four-lane load stays inside the slice. Even at usize::MAX
-- rounding down leaves at most three elements to the scalar path.
theorem vectorPrefix (len : Usize) :
    ∃ n : Usize, reuse.lanes len = .ok n ∧ n.val % 4 = 0 ∧
      n.val ≤ len.val ∧ len.val - n.val < 4 := by
  obtain ⟨q, hq, qv⟩ := UScalar.div_spec len (y := 4#usize) (by decide)
  change q.val = len.val / 4 at qv
  have limit : len.val ≤ UScalar.max .Usize := by
    rw [UScalar.max_def]
    have bound := len.hBounds
    omega
  obtain ⟨n, hn, nv⟩ := product q 4#usize (by change q.val * 4 ≤ _; omega)
  change n.val = q.val * 4 at nv
  exact ⟨n, by simp [reuse.lanes, hq, hn], by omega, by omega, by omega⟩

theorem causalBatch (tokens capacity : Usize) :
    reuse.causal_batch tokens capacity = .ok (decide
      (0 < tokens.val ∧ tokens.val ≤ capacity.val)) := by
  by_cases h : 0 < tokens.val <;> simp [reuse.causal_batch, h]

-- The natural-number ceiling remains valid up to the largest usize.
-- The extracted implementation never forms jobs + 15 in machine arithmetic.
theorem tileCount (jobs : Usize) :
    ∃ n : Usize, reuse.tiles jobs = .ok n ∧ n.val = (jobs.val + 15) / 16 := by
  by_cases empty : jobs = 0#usize
  · subst jobs
    exact ⟨0#usize, by simp [reuse.tiles], by decide⟩
  have positive : 1 ≤ jobs.val := by
    have nonzero : jobs.val ≠ 0 := by
      intro zero
      apply empty
      apply UScalar.eq_of_val_eq
      exact zero
    omega
  have limit : jobs.val ≤ UScalar.max .Usize := by
    rw [UScalar.max_def]
    have bound := jobs.hBounds
    omega
  obtain ⟨last, hl, lv⟩ := difference jobs 1#usize positive
  change last.val = jobs.val - 1 at lv
  obtain ⟨tile, ht, tv⟩ := UScalar.div_spec last (y := 16#usize) (by decide)
  change tile.val = last.val / 16 at tv
  obtain ⟨n, hn, nv⟩ := sum tile 1#usize (by change tile.val + 1 ≤ _; omega)
  change n.val = tile.val + 1 at nv
  exact ⟨n, by simp [reuse.tiles, empty, hl, ht, hn], by omega⟩

theorem matchingExperts (first second : Usize) :
    reuse.pair first second = .ok true ↔ first = second := by
  simp [reuse.pair]

private def widthFits (n w : Nat) :=
  w ≤ n ∧ (w = 0 ∨ w = 1 ∨ w = 2 ∨ w = 4 ∨ w = 8) ∧
    (w = 8 ∨ n = 0 ∨ n < 2 * w) ∧ (0 < n → n - w < n)

-- The largest supported group that fits always advances a nonempty run.
theorem expertGroup (n : Usize) :
    ∃ w : Usize, reuse.group_size n = .ok w ∧ widthFits n.val w.val := by
  by_cases eight : n ≥ 8#usize
  · refine ⟨8#usize, by simp [reuse.group_size, eight], ?_⟩
    change n.val ≥ 8 at eight
    change widthFits n.val 8
    unfold widthFits
    omega
  by_cases four : n ≥ 4#usize
  · refine ⟨4#usize, by simp [reuse.group_size, eight, four], ?_⟩
    change ¬n.val ≥ 8 at eight
    change n.val ≥ 4 at four
    change widthFits n.val 4
    unfold widthFits
    omega
  by_cases two : n ≥ 2#usize
  · refine ⟨2#usize, by simp [reuse.group_size, eight, four, two], ?_⟩
    change ¬n.val ≥ 4 at four
    change n.val ≥ 2 at two
    change widthFits n.val 2
    unfold widthFits
    omega
  refine ⟨n, by simp [reuse.group_size, eight, four, two], ?_⟩
  change ¬n.val ≥ 2 at two
  unfold widthFits
  omega

-- Tile admission uses remainders. Even the largest invalid input can
-- be rejected without first multiplying the dimensions together.
theorem expertTile (rows columns offset : Usize) :
    reuse.tiled rows columns offset = .ok (decide
      (0 < rows.val ∧ 0 < columns.val ∧ rows.val % 8 = 0 ∧
        columns.val % 128 = 0 ∧ offset.val % 32 = 0)) := by
  obtain ⟨r, hr, rv⟩ := remainder rows 8#usize (by decide)
  obtain ⟨c, hc, cv⟩ := remainder columns 128#usize (by decide)
  obtain ⟨o, ho, ov⟩ := remainder offset 32#usize (by decide)
  change r.val = rows.val % 8 at rv
  change c.val = columns.val % 128 at cv
  change o.val = offset.val % 32 at ov
  have zero (x : Usize) : x = 0#usize ↔ x.val = 0 :=
    ⟨fun h => by rw [h]; rfl, fun h => UScalar.eq_of_val_eq h⟩
  simp [reuse.tiled, hr, hc, ho, zero, rv, cv, ov]
  split_ifs <;> simp_all

theorem projectionTile (rows columns offset : Usize) :
    reuse.q8_tiled rows columns offset = .ok (decide
      (0 < rows.val ∧ 0 < columns.val ∧ rows.val % 8 = 0 ∧
        columns.val % 64 = 0 ∧ offset.val % 16 = 0)) := by
  obtain ⟨r, hr, rv⟩ := remainder rows 8#usize (by decide)
  obtain ⟨c, hc, cv⟩ := remainder columns 64#usize (by decide)
  obtain ⟨o, ho, ov⟩ := remainder offset 16#usize (by decide)
  change r.val = rows.val % 8 at rv
  change c.val = columns.val % 64 at cv
  change o.val = offset.val % 16 at ov
  have zero (x : Usize) : x = 0#usize ↔ x.val = 0 :=
    ⟨fun h => by rw [h]; rfl, fun h => UScalar.eq_of_val_eq h⟩
  simp [reuse.q8_tiled, hr, hc, ho, zero, rv, cv, ov]
  split_ifs <;> simp_all

-- One horizontal block per complete stripe, including the last one.
theorem projectionGrid (rows : Usize) (whole : rows.val % 8 = 0) :
    ∃ blocks : Usize, reuse.q8_stripes rows = .ok blocks ∧ blocks.val * 8 = rows.val := by
  obtain ⟨q, hq, qv⟩ := UScalar.div_spec rows (y := 8#usize) (by decide)
  change q.val = rows.val / 8 at qv
  exact ⟨q, by simpa [reuse.q8_stripes] using hq, by omega⟩

-- The specification uses unbounded arithmetic. Both refusal and
-- success must return normally, even if the product would overflow.
theorem outputRange (start rows jobs capacity : Usize) :
    if rows ≠ 0#usize ∧ jobs ≠ 0#usize ∧ start.val + rows.val * jobs.val ≤ capacity.val then
      ∃ stop : Usize, reuse.output_end start rows jobs capacity = .ok (some stop) ∧
        stop.val = start.val + rows.val * jobs.val
    else reuse.output_end start rows jobs capacity = .ok none := by
  by_cases hr : rows = 0#usize
  · simp [reuse.output_end, hr]
  by_cases hj : jobs = 0#usize
  · simp [reuse.output_end, hr, hj]
  by_cases hs : start > capacity
  · have tooLarge : ¬start.val + rows.val * jobs.val ≤ capacity.val := by
      change capacity.val < start.val at hs
      omega
    simp [reuse.output_end, hr, hj, hs, tooLarge]
  have nz : jobs.val ≠ 0 := fun eq => hj (UScalar.eq_of_val_eq eq)
  have room : start.val ≤ capacity.val := Nat.le_of_not_gt hs
  obtain ⟨free, hf, fv⟩ := difference capacity start room
  obtain ⟨limit, hl, lv⟩ := UScalar.div_spec free (y := jobs) nz
  have fits : rows.val ≤ limit.val ↔ start.val + rows.val * jobs.val ≤ capacity.val := by
    rw [lv, Nat.le_div_iff_mul_le (Nat.pos_of_ne_zero nz), fv]
    omega
  by_cases tooMany : limit.val < rows.val
  · have exceeds := mt fits.mpr (Nat.not_le_of_lt tooMany)
    simp [reuse.output_end, hr, hj, hs, hf, hl, tooMany, exceeds]
  have ok := fits.mp (Nat.le_of_not_gt tooMany)
  have bound : capacity.val ≤ UScalar.max .Usize := by
    rw [UScalar.max_def]
    have h := capacity.hBounds
    omega
  obtain ⟨len, hp, pv⟩ := product rows jobs (by omega)
  obtain ⟨stop, he, ev⟩ := sum start len (by omega)
  rw [ite_eq_left (And.intro hr (And.intro hj ok))]
  exact ⟨stop, by simp [reuse.output_end, hr, hj, hs, hf, hl, tooMany, hp, he], by omega⟩

-- Place two equally shaped results side by side. Every cell of the
-- first precedes every source in the second, even at exact capacity.
theorem pairedOutputs (rows jobs capacity : Usize) (hr : rows ≠ 0#usize)
    (hj : jobs ≠ 0#usize) (fits : 2 * (rows.val * jobs.val) ≤ capacity.val) :
    ∃ mid stop : Usize,
      reuse.output_end 0#usize rows jobs capacity = .ok (some mid) ∧
      reuse.output_end mid rows jobs capacity = .ok (some stop) ∧
      mid.val = rows.val * jobs.val ∧ stop.val = 2 * mid.val ∧ stop.val ≤ capacity.val ∧
      ∀ i j : Nat, i < mid.val → j < mid.val → i < mid.val + j ∧ mid.val + j < stop.val := by
  have first := outputRange 0#usize rows jobs capacity
  have room : (0#usize).val + rows.val * jobs.val ≤ capacity.val := by
    change 0 + rows.val * jobs.val ≤ capacity.val
    omega
  rw [ite_eq_left (And.intro hr (And.intro hj room))] at first
  obtain ⟨mid, hm, mv⟩ := first
  change mid.val = 0 + rows.val * jobs.val at mv
  have second := outputRange mid rows jobs capacity
  have again : mid.val + rows.val * jobs.val ≤ capacity.val := by omega
  rw [ite_eq_left (And.intro hr (And.intro hj again))] at second
  obtain ⟨stop, he, ev⟩ := second
  refine ⟨mid, stop, hm, he, by omega, by omega, by omega, ?_⟩
  intro i j hi hj'
  omega

private theorem tileLimit : 272 ≤ UScalar.max .Usize := by
  rw [UScalar.max_def]
  have bound := (272#usize).hBounds
  change 272 < 2 ^ UScalarTy.Usize.numBits at bound
  omega

-- The code shuffle brings a lane's two four-byte words together.
-- It preserves their order and keeps each word in its own group.
theorem projectionPayload (i : Usize) (hi : i.val < 32) :
    ∃ p : Usize, reuse.q8_payload i = .ok p ∧ p.val < 32 ∧
      p.val = i.val / 4 % 4 * 8 + i.val / 16 * 4 + i.val % 4 := by
  have limit := tileLimit
  obtain ⟨q, hq, qv⟩ := UScalar.div_spec i (y := 4#usize) (by decide)
  change q.val = i.val / 4 at qv
  obtain ⟨g, hg, gv⟩ := remainder q 4#usize (by decide)
  change g.val = q.val % 4 at gv
  obtain ⟨a, ha, av⟩ := product g 8#usize (by change g.val * 8 ≤ _; omega)
  change a.val = g.val * 8 at av
  obtain ⟨half, hh, hv⟩ := UScalar.div_spec i (y := 16#usize) (by decide)
  change half.val = i.val / 16 at hv
  obtain ⟨b, hb, bv⟩ := product half 4#usize (by change half.val * 4 ≤ _; omega)
  change b.val = half.val * 4 at bv
  obtain ⟨base, hs, sv⟩ := sum a b (by omega)
  obtain ⟨low, hl, lv⟩ := remainder i 4#usize (by decide)
  change low.val = i.val % 4 at lv
  obtain ⟨p, hp, pv⟩ := sum base low (by omega)
  exact ⟨p, by simp [reuse.q8_payload, hq, hg, ha, hh, hb, hs, hl, hp], by omega, by omega⟩

-- The first two bytes of each row hold its half scale. The following
-- index is in paired order as supplied by projectionPayload.
theorem projectionByte (row byte : Usize) (hr : row.val < 8) (hb : byte.val < 34) :
    ∃ p : Usize, reuse.q8_byte row byte = .ok p ∧ p.val < 272 ∧
      p.val = if byte.val < 2 then row.val * 2 + byte.val
              else 16 + row.val * 32 + (byte.val - 2) := by
  have limit := tileLimit
  by_cases small : byte.val < 2
  · obtain ⟨r, hr', rv⟩ := product row 2#usize (by change row.val * 2 ≤ _; omega)
    change r.val = row.val * 2 at rv
    obtain ⟨p, hp, pv⟩ := sum r byte (by omega)
    exact ⟨p, by simp [reuse.q8_byte, small, hr', hp], by omega, by rw [ite_eq_left small, pv, rv]⟩
  · obtain ⟨r, hr', rv⟩ := product row 32#usize (by change row.val * 32 ≤ _; omega)
    change r.val = row.val * 32 at rv
    obtain ⟨base, hs, sv⟩ := sum 16#usize r (by change 16 + r.val ≤ _; omega)
    change base.val = 16 + r.val at sv
    obtain ⟨i, hi, iv⟩ := difference byte 2#usize (by change 2 ≤ byte.val; omega)
    change i.val = byte.val - 2 at iv
    obtain ⟨p, hp, pv⟩ := sum base i (by omega)
    exact ⟨p, by simp [reuse.q8_byte, small, hr', hs, hi, hp], by omega,
      by rw [ite_eq_right small, pv, sv, rv, iv]⟩

-- Compose the actual extracted functions. The payload lies past all
-- scales and recovers the original row and the source byte within it.
theorem projectionCode (row i : Usize) (hr : row.val < 8) (hi : i.val < 32) :
    ∃ p : Usize, (do
        let k ← reuse.q8_payload i
        let b ← 2#usize + k
        reuse.q8_byte row b) = .ok p ∧
      16 ≤ p.val ∧ p.val < 272 ∧ (p.val - 16) / 32 = row.val ∧
      p.val % 8 / 4 = i.val / 16 ∧ (p.val - 16) % 32 / 8 = i.val / 4 % 4 ∧
      p.val % 4 = i.val % 4 := by
  have limit := tileLimit
  obtain ⟨k, hk, small, kv⟩ := projectionPayload i hi
  obtain ⟨b, hb, bv⟩ := sum 2#usize k (by change 2 + k.val ≤ _; omega)
  change b.val = 2 + k.val at bv
  obtain ⟨p, hp, bound, pv⟩ := projectionByte row b hr (by omega)
  rw [ite_eq_right (by omega : ¬b.val < 2)] at pv
  refine ⟨p, by simp [hk, hb, hp], ?_, bound, ?_, ?_, ?_, ?_⟩ <;> omega

theorem inputEncoding (a b : Bool) (m n : Usize) :
    reuse.same_input a b m n = .ok true ↔ a = b ∧ m = n := by
  cases a <;> cases b <;> simp [reuse.same_input]

theorem rewindAdmission (saved retained : Usize) (same : Bool) :
    reuse.rewind saved retained same = .ok true ↔
      saved ≠ 0#usize ∧ saved ≤ retained ∧ same = true := by
  by_cases empty : saved = 0#usize
  · simp [reuse.rewind, empty]
  by_cases inside : saved ≤ retained <;> simp [reuse.rewind, empty, inside]

-- Prove both results of the budget check, including the subtraction
-- guard when prior reservations already exceed available memory.
theorem checkpointBudget (required reserved available : Usize) :
    reuse.fits required reserved available =
      .ok (decide (required.val + reserved.val ≤ available.val)) := by
  by_cases room : reserved.val ≤ available.val
  · obtain ⟨free, hf, fv⟩ := difference available reserved room
    have exactFit : required.val ≤ free.val ↔ required.val + reserved.val ≤ available.val := by
      omega
    simp [reuse.fits, room, hf, exactFit]
  · have tooLarge : ¬required.val + reserved.val ≤ available.val := by omega
    simp [reuse.fits, room, tooLarge]

theorem attentionReject (start len capacity top : Usize) (h : ¬admits start len capacity top) :
    schedule.attention start len capacity top = .ok none := by
  by_cases hl : len = 0#usize
  · simp [schedule.attention, hl]
  by_cases hb : len > 64#usize
  · simp [schedule.attention, hl, hb]
  by_cases ht : top = 0#usize
  · simp [schedule.attention, hl, hb, ht]
  by_cases hs : start > capacity
  · simp [schedule.attention, hl, hb, ht, hs]
  have room : start.val ≤ capacity.val := Nat.le_of_not_gt hs
  obtain ⟨available, ha, hav⟩ := difference capacity start room
  have tooMany : available.val < len.val := by
    change ¬len.val > 64 at hb
    by_contra ok
    exact h ⟨hl, by omega, ht, by omega⟩
  simp [schedule.attention, hl, hb, ht, hs, ha, tooMany]

theorem attentionAccept (start len capacity top : Usize) (h : admits start len capacity top) :
    ∃ dense : Usize, schedule.attention start len capacity top = .ok (some dense) ∧
      dense.val = min (top.val - start.val) len.val := by
  obtain ⟨hl, bound, ht, fits⟩ := h
  have hb : ¬len > 64#usize := Nat.not_lt.mpr bound
  have room : start.val ≤ capacity.val := by omega
  have hs : ¬start > capacity := Nat.not_lt.mpr room
  obtain ⟨available, ha, hav⟩ := difference capacity start room
  have enough : ¬available.val < len.val := by omega
  by_cases sparse : start ≥ top
  · refine ⟨0#usize, by simp [schedule.attention, hl, hb, ht, hs, ha, enough, sparse], ?_⟩
    change start.val ≥ top.val at sparse
    change 0 = min (top.val - start.val) len.val
    omega
  have diff : start.val ≤ top.val := Nat.le_of_lt (Nat.lt_of_not_ge sparse)
  obtain ⟨left, hd, hv⟩ := difference top start diff
  by_cases crosses : left.val < len.val
  · refine ⟨left, by simp [schedule.attention, hl, hb, ht, hs, ha, enough, sparse, hd, crosses], ?_⟩
    omega
  · refine ⟨len, by simp [schedule.attention, hl, hb, ht, hs, ha, enough, sparse, hd, crosses], ?_⟩
    omega

-- A row can see itself and no future token. The sparse suffix starts
-- exactly when this visible count exceeds the configured top count.
theorem attentionCausal (start len capacity top dense row : Usize)
    (h : schedule.attention start len capacity top = .ok (some dense))
    (inBatch : row.val < len.val) :
    ∃ seen : Usize, schedule.visible start row = .ok seen ∧
      seen.val = start.val + row.val + 1 ∧ seen.val ≤ capacity.val ∧
      (row.val < dense.val ↔ seen.val ≤ top.val) := by
  have valid : admits start len capacity top := by
    by_contra bad
    rw [attentionReject _ _ _ _ bad] at h
    simp at h
  obtain ⟨n, ack, count⟩ := attentionAccept _ _ _ _ valid
  rw [h] at ack
  have same : dense = n := by simpa using ack
  subst n
  have fits := valid.2.2.2
  have limit : capacity.val ≤ UScalar.max .Usize := by
    rw [UScalar.max_def]
    have bound := capacity.hBounds
    omega
  obtain ⟨atRow, hi, iv⟩ := sum start row (by omega)
  obtain ⟨seen, hn, nv⟩ := sum atRow 1#usize (by change atRow.val + 1 ≤ _; omega)
  change seen.val = atRow.val + 1 at nv
  exact ⟨seen, by simp [schedule.visible, hi, hn], by omega, by omega, by omega⟩

-- The encoder reads one complete sequence. An empty input cannot supply
-- a first row for pooling, and the last position must fit the table.
theorem encoderInput (n capacity : Usize) :
    bounds.admits n capacity = .ok true ↔ 0 < n.val ∧ n.val ≤ capacity.val := by
  by_cases pos : n > 0#usize
  · change 0 < n.val at pos
    simp [bounds.admits, pos]
  · change ¬0 < n.val at pos
    simp [bounds.admits, pos]

theorem encoderToken (id vocab : Usize) :
    bounds.accepts id vocab = .ok true ↔ id.val < vocab.val := by
  simp [bounds.accepts]

-- The result is total, including a zero divisor and an incomplete head.
-- Positive results partition all features with no rounded-away columns.
theorem encoderWidth (hidden heads : Usize) :
    ∃ width : Usize, bounds.head_width hidden heads = .ok width ∧
      width.val = (if heads.val = 0 ∨ hidden.val % heads.val ≠ 0 then 0
                   else hidden.val / heads.val) := by
  by_cases noHeads : heads = 0#usize
  · subst heads
    exact ⟨0#usize, by simp [bounds.head_width], by simp⟩
  have pos : heads.val ≠ 0 := fun hz => noHeads (UScalar.eq_of_val_eq hz)
  obtain ⟨tail, rem, value⟩ := remainder hidden heads pos
  by_cases full : tail = 0#usize
  · have whole : hidden.val % heads.val = 0 := by rw [← value, full]; rfl
    obtain ⟨w, div, hw⟩ := UScalar.div_spec hidden (y := heads) pos
    exact ⟨w, by simp [bounds.head_width, noHeads, rem, full, div], by simp [pos, whole, hw]⟩
  · have partialHead : hidden.val % heads.val ≠ 0 := by
      rw [← value]
      exact fun hz => full (UScalar.eq_of_val_eq hz)
    exact ⟨0#usize, by simp [bounds.head_width, noHeads, rem, full], by simp [partialHead]⟩

theorem encoderHeads (hidden heads width : Usize)
    (hw : bounds.head_width hidden heads = .ok width) (valid : 0 < width.val) :
    0 < heads.val ∧ heads.val * width.val = hidden.val := by
  obtain ⟨w, ack, value⟩ := encoderWidth hidden heads
  rw [hw] at ack
  have same : width = w := by simpa using ack
  subst w
  split at value
  · omega
  · rename_i whole
    have complete : hidden.val % heads.val = 0 := by omega
    refine ⟨by omega, ?_⟩
    rw [value, Nat.mul_div_cancel' (Nat.dvd_of_mod_eq_zero complete)]

-- Padding never contributes a row. The mean consumes exactly all present
-- rows and the classifier representation consumes exactly the first.
theorem encoderPooling (mode n : Usize) :
    ∃ used : Usize, bounds.pool_rows mode n = .ok used ∧ used.val ≤ n.val ∧
      used.val = (if mode = 1#usize then n.val else if mode = 2#usize then min n.val 1 else 0) := by
  by_cases mean : mode = 1#usize
  · exact ⟨n, by simp [bounds.pool_rows, mean], le_rfl, by simp [mean]⟩
  by_cases cls : mode = 2#usize
  · by_cases present : n > 0#usize
    · refine ⟨1#usize, by simp [bounds.pool_rows, cls, present], ?_, ?_⟩
      · exact present
      · change 0 < n.val at present
        simp [cls, min_eq_right (show 1 ≤ n.val by omega)]
    · refine ⟨0#usize, by simp [bounds.pool_rows, cls, present], Nat.zero_le _, ?_⟩
      change ¬0 < n.val at present
      simp [cls, Nat.eq_zero_of_not_pos present]
  · exact ⟨0#usize, by simp [bounds.pool_rows, mean, cls], Nat.zero_le _, by simp [mean, cls]⟩

end Qualification
