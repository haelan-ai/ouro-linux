-- SPDX-License-Identifier: MPL-2.0
import Std

/-! Necessary conditions for comparing decoder predictions and encoder traces. The scores below
    are integers in any common fixed unit. No floating point assumptions. -/
namespace Fidelity

-- Feed both decoders the reference choice, even if their predictions differ.
def prefixes (prompt : List Nat) : List Nat → List (List Nat)
  | [] => []
  | t :: ts => prompt :: prefixes (prompt ++ [t]) ts

theorem position (prompt choices : List Nat) (i : Nat) (hi : i < choices.length) :
    (prefixes prompt choices)[i]? = some (prompt ++ choices.take i) := by
  induction choices generalizing prompt i with
  | nil => simp at hi
  | cons t ts ih =>
    cases i with
    | zero => simp [prefixes]
    | succ i =>
      simp only [List.length_cons, Nat.succ_lt_succ_iff] at hi
      simp [prefixes, ih (prompt ++ [t]) i hi]

-- The end of either trace alone is insufficient.
def covers {α : Type} (accept : α → Prop) : Nat → List α → Prop
  | 0, [] => True
  | n+1, x :: xs => accept x ∧ covers accept n xs
  | _, _ => False

theorem coverage {α : Type} (accept : α → Prop) (n : Nat) (xs : List α) :
    covers accept n xs ↔ xs.length = n ∧ ∀ x ∈ xs, accept x := by
  induction n generalizing xs with
  | zero => cases xs <;> simp [covers]
  | succ n ih => cases xs <;> simp [covers, ih, and_left_comm]

-- One checkpoint for the embedding table and one per layer, followed
-- by the pooled vector. Each cell is a comparison against the same
-- reference coordinate. The caller supplies the numerical predicate.
def encoderTrace {α : Type} (accept : α → Prop) (layers tokens hidden : Nat)
    (states : List (List α)) (pooled : List α) : Prop :=
  covers (covers accept (tokens * hidden)) (layers + 1) states ∧ covers accept hidden pooled

theorem encoderCoverage {α : Type} (accept : α → Prop) (layers tokens hidden : Nat)
    (states : List (List α)) (pooled : List α) :
    encoderTrace accept layers tokens hidden states pooled ↔
    (states.length = layers + 1 ∧
      ∀ row ∈ states, row.length = tokens * hidden ∧ ∀ x ∈ row, accept x) ∧
    pooled.length = hidden ∧ ∀ x ∈ pooled, accept x := by
  simp only [encoderTrace, coverage]

-- Recover the original token and feature from any valid flattened
-- coordinate. In particular, the last feature of a row cannot alias
-- the first feature of the next row.
theorem encoderCoordinate (tokens hidden t f : Nat) (ht : t < tokens) (hf : f < hidden) :
    let i := t * hidden + f
    i < tokens * hidden ∧ i / hidden = t ∧ i % hidden = f := by
  dsimp
  have pos : 0 < hidden := Nat.zero_lt_of_lt hf
  have row : (t * hidden + f) / hidden = t := by
    rw [Nat.add_comm, Nat.add_mul_div_right _ _ pos, Nat.div_eq_of_lt hf, Nat.zero_add]
  exact ⟨(Nat.div_lt_iff_lt_mul pos).mp (by rw [row]; exact ht),
    row, by rw [Nat.mul_add_mod_self_right, Nat.mod_eq_of_lt hf]⟩

-- The dense encoder admits both directions of an attention pair,
-- including a later key for an earlier query.
theorem encoderAttention (tokens q k : Nat) (hq : q < tokens) (hk : k < tokens) :
    q * tokens + k < tokens * tokens ∧ k * tokens + q < tokens * tokens ∧
    (q * tokens + k = k * tokens + q ↔ q = k) := by
  obtain ⟨a, qa, _⟩ := encoderCoordinate tokens tokens q k hq hk
  obtain ⟨b, kb, _⟩ := encoderCoordinate tokens tokens k q hk hq
  refine ⟨a, b, ?_, ?_⟩
  · intro same
    rw [same, kb] at qa
    exact qa.symm
  · rintro rfl
    rfl

-- A winner separated from every other score by more than twice the
-- maximum absolute error remains the unique winner.
theorem stable {ι : Type} (ref native : ι → Int) (best : ι) (ε : Int)
    (bound : ∀ i, ref i - ε ≤ native i ∧ native i ≤ ref i + ε)
    (gap : ∀ i, i ≠ best → ref i + 2 * ε < ref best) :
    ∀ i, i ≠ best → native i < native best := by
  intro i hi
  have := gap i hi
  have := (bound best).1
  have := (bound i).2
  omega

-- At the boundary a strict winner may become a tie.
theorem sharp : ∃ a b x y ε : Int, a - b = 2 * ε ∧ ε > 0 ∧
    a - ε ≤ x ∧ x ≤ a + ε ∧ b - ε ≤ y ∧ y ≤ b + ε ∧ x = y :=
  ⟨2, 0, 1, 1, 1, by decide⟩

-- Every byte has one location among the four lanes and eight slots
-- of a 32-byte block. This says nothing about floating point rounding.
theorem bytePartition (i : Nat) (h : i < 32) :
    ∃ slot : Nat, slot < 8 ∧
      i = 16 * (slot / 4) + 4 * ((i / 4) % 4) + slot % 4 ∧
      ∀ g s : Nat, g < 4 → s < 8 → i = 16 * (s / 4) + 4 * g + s % 4 →
        g = (i / 4) % 4 ∧ s = slot := by
  refine ⟨4 * (i / 16) + i % 4, by omega, by omega, ?_⟩
  intro g s hg hs hi
  omega

-- The Nano comparison interleaves three streams. Within the reported
-- width each reference index names exactly one feature and one stream.
theorem streamIndex (width i : Nat) (hi : i < 3 * width) :
    ∃ f s : Nat, f < width ∧ s < 3 ∧ i = 3 * f + s ∧
      ∀ f' s' : Nat, s' < 3 → i = 3 * f' + s' → f' = f ∧ s' = s := by
  refine ⟨i / 3, i % 3, by omega, by omega, by omega, ?_⟩
  intro f' s' hs he
  omega

-- A decoder state includes all recurrent memory, position, and attention
-- history. Cutting a prompt into consecutive blocks cannot alter the
-- result if a block implements these same ordered transitions.
theorem cut {S T : Type} (step : S → T → S) (s : S) (xs : List T) (n : Nat) :
    (xs.drop n).foldl step ((xs.take n).foldl step s) = xs.foldl step s := by
  rw [← List.foldl_append, List.take_append_drop]

theorem batches {S T : Type} (step : S → T → S) (s : S) (chunks : List (List T)) :
    chunks.foldl (fun state chunk => chunk.foldl step state) s =
      chunks.flatten.foldl step s := by
  induction chunks generalizing s with
  | nil => rfl
  | cons head rest ih => simp [List.foldl_append, ih]

-- At a checkpoint only the agreed prefix survives. The previous suffix
-- has no place in the initial state of the next turn.
theorem restored {S T : Type} (step : S → T → S) (s saved : S)
    (initial suffix : List T) (exactState : saved = initial.foldl step s) :
    suffix.foldl step saved = (initial ++ suffix).foldl step s := by
  rw [List.foldl_append, exactState]

-- A checkpoint may precede the requested rewind. Replay the gap, then
-- the replacement. The saved state includes attention and recurrence.
theorem rewindGap {S T : Type} (step : S → T → S) (s saved : S)
    (checkpoint retained replacement : List T)
    (same : checkpoint = retained.take checkpoint.length)
    (exactState : saved = checkpoint.foldl step s) :
    replacement.foldl step ((retained.drop checkpoint.length).foldl step saved) =
      (retained ++ replacement).foldl step s := by
  rw [List.foldl_append, exactState]
  have initial := congrArg (fun xs => xs.foldl step s) same
  rw [show checkpoint.foldl step s = _ from initial, cut]

-- Each plain Q8 group has one lane in one of two sets of eight jobs.
-- Group zero owns the store. A tail lane can read the last valid input
-- without writing it again because its unclamped job fails the guard.
theorem tileOwner (jobs job group : Nat) (hj : job < jobs) (hg : group < 4) :
    ∃ tile lane half : Nat, tile < (jobs + 15) / 16 ∧ lane < 32 ∧ half < 2 ∧
      lane % 4 = group ∧ job = 16 * tile + lane / 4 + 8 * half ∧
      min job (jobs - 1) = job ∧
      ∀ t l h : Nat, l < 32 → h < 2 → l % 4 = group →
        job = 16 * t + l / 4 + 8 * h → t = tile ∧ l = lane ∧ h = half := by
  refine ⟨job / 16, 4 * (job % 8) + group, job % 16 / 8,
    by omega, by omega, by omega, by omega, by omega, by omega, ?_⟩
  intro t l h hl hh g e
  omega

-- The packed batch assigns two adjacent rows to each of four warps.
theorem projectionRows (rows row : Nat) (whole : rows % 8 = 0) (valid : row < rows) :
    ∃ stripe warp r : Nat, stripe < rows / 8 ∧ warp < 4 ∧ r < 2 ∧
      row = 8 * stripe + 2 * warp + r ∧
      ∀ s w i : Nat, w < 4 → i < 2 → row = 8 * s + 2 * w + i →
        s = stripe ∧ w = warp ∧ i = r := by
  refine ⟨row / 8, row % 8 / 2, row % 2, by omega, by omega, by omega, by omega, ?_⟩
  intro s w i hw hi eq
  omega

-- Each lane accumulates four jobs in each row. Bank zero and group
-- zero name the unique writer for every valid job, including a tail.
theorem projectionOwner (jobs job bank group : Nat)
    (hj : job < jobs) (hb : bank < 2) (hg : group < 4) :
    ∃ tile lane slot : Nat, tile < (jobs + 15) / 16 ∧ lane < 32 ∧ slot < 4 ∧
      lane / 16 = bank ∧ lane % 4 = group ∧
      job = 16 * tile + lane / 4 % 4 + 4 * slot ∧
      ∀ t l i : Nat, l < 32 → i < 4 → l / 16 = bank → l % 4 = group →
        job = 16 * t + l / 4 % 4 + 4 * i → t = tile ∧ l = lane ∧ i = slot := by
  refine ⟨job / 16, 16 * bank + 4 * (job % 4) + group, job % 16 / 4,
    by omega, by omega, by omega, by omega, by omega, by omega, ?_⟩
  intro t l i hl hi eb eg eq
  omega

-- Jobs are bounded by grid.y, and packing admits at most 48 KiB per
-- stripe. Even the advance past the final pair fits a u32 block index.
theorem projectionInput (jobs blocks job pair bank : Nat) (positive : 0 < jobs)
    (grid : jobs ≤ 65535 * 16) (stripe : blocks * 272 ≤ 48 * 1024)
    (full : 2 * pair + 1 < blocks) (hb : bank < 2) :
    let source := min job (jobs - 1)
    let index := source * blocks + bank + 2 * pair
    (job < jobs → source = job) ∧ index < jobs * blocks ∧ index + 2 < 2 ^ 32 := by
  dsimp only
  have next := Nat.mul_le_mul_right blocks (show min job (jobs - 1) + 1 ≤ jobs by omega)
  rw [Nat.succ_mul] at next
  have limit := Nat.mul_le_mul grid (show blocks ≤ 180 by omega)
  omega

-- The next matrix starts at the exclusive end of this one. No output
-- cell may occupy its predecessor's prefix or its successor's suffix.
theorem outputSlot (start rows jobs row job capacity : Nat)
    (hr : row < rows) (hj : job < jobs) (fits : start + rows * jobs ≤ capacity) :
    let index := start + job * rows + row
    start ≤ index ∧ index < start + rows * jobs ∧ index < capacity := by
  dsimp only
  have next := Nat.mul_le_mul_right rows (show job + 1 ≤ jobs by omega)
  rw [Nat.succ_mul, Nat.mul_comm jobs rows] at next
  omega

-- The second projection follows the first in the same allocation.
-- A writer consumes both cells at its own index before replacing the
-- first. Even the operand order of a rounded addition stays fixed.
private def addCell {A : Type} (add : A → A → A) (n : Nat)
    (buffer : Nat → A) (i : Nat) : Nat → A :=
  fun j => if j = i then add (buffer i) (buffer (n + i)) else buffer j

theorem projectionSum {A : Type} (add : A → A → A) (n : Nat)
    (buffer : Nat → A) (order : List Nat) (unique : order.Nodup)
    (inside : ∀ i ∈ order, i < n) (j : Nat) :
    order.foldl (addCell add n) buffer j =
      if j ∈ order then add (buffer j) (buffer (n + j)) else buffer j := by
  induction order generalizing buffer with
  | nil => simp
  | cons i tail ih =>
    obtain ⟨fresh, rest⟩ := List.nodup_cons.mp unique
    have hi := inside i (by simp)
    have valid : ∀ k ∈ tail, k < n := fun k hk => inside k (by simp [hk])
    rw [List.foldl_cons, ih _ rest valid]
    by_cases same : j = i
    · subst j
      simp [fresh, addCell]
    · have disjoint : n + j ≠ i := by omega
      simp [same, disjoint, addCell]

-- The integer subtotal of two packed four-byte products fits in i32.
-- This bound also covers every partial sum up to a full 32-byte block.
private def dot (pairs : List (Int × Int)) :=
  (pairs.map (fun p => p.1 * p.2)).sum

private theorem dotBound (limit : Nat) (pairs : List (Int × Int))
    (bytes : ∀ p ∈ pairs, p.1.natAbs ≤ limit ∧ p.2.natAbs ≤ 128) :
    (dot pairs).natAbs ≤ (limit * 128) * pairs.length := by
  induction pairs with
  | nil => simp [dot]
  | cons p ps ih =>
    have hp := bytes p (by simp)
    have first : (p.1 * p.2).natAbs ≤ limit * 128 := by
      rw [Int.natAbs_mul]
      exact Nat.mul_le_mul hp.1 hp.2
    have rest := ih (fun q h => bytes q (by simp [h]))
    simp only [dot, List.map_cons, List.sum_cons, List.length_cons]
    change (p.1 * p.2 + dot ps).natAbs ≤ limit * 128 * (ps.length + 1)
    apply Nat.le_trans (Int.natAbs_add_le _ _)
    rw [Nat.mul_succ]
    omega

theorem packedDot (low high : List (Int × Int))
    (bytes : ∀ p ∈ low ++ high, p.1.natAbs ≤ 128 ∧ p.2.natAbs ≤ 128)
    (width : low.length + high.length ≤ 32) :
    dot low + dot high = dot (low ++ high) ∧
      (dot (low ++ high)).natAbs ≤ 524288 := by
  refine ⟨by simp [dot], ?_⟩
  have bound := dotBound 128 _ bytes
  rw [List.length_append] at bound
  omega

-- Four lanes each use two packed signed products. Lane i takes the
-- ith four-byte chunk from both halves. The two butterfly exchanges
-- change only the integer order, before the common scales are applied.
theorem fourLaneDot (low high : Nat → Int) :
    let lane := fun i => low i + high i
    ((lane 0 + lane 1) + (lane 2 + lane 3)) =
      (low 0 + low 1 + low 2 + low 3) + (high 0 + high 1 + high 2 + high 3) := by
  dsimp
  omega

-- Eight 34-byte blocks become sixteen scale bytes followed by eight
-- payloads. Pair the words four positions apart, keeping each byte in
-- the same word and lane. The inverse separates scales from payloads.
private def projectionAddress (r b : Nat) :=
  if b < 2 then r * 2 + b else
    let i := b - 2
    16 + r * 32 + (i / 4 % 4 * 8 + i / 16 * 4 + i % 4)

private def projectionSource (p : Nat) :=
  if p < 16 then (p / 2, p % 2) else
    let i := (p - 16) % 32
    ((p - 16) / 32, 2 + i / 4 % 2 * 16 + i / 8 * 4 + i % 4)

set_option maxRecDepth 4096 in
theorem projectionRoundTrip : ∀ row : Fin 8, ∀ byte : Fin 34,
    let p := projectionAddress row.val byte.val
    p < 272 ∧ projectionSource p = (row.val, byte.val) := by decide

set_option maxRecDepth 4096 in
theorem projectionComplete : ∀ p : Fin 272,
    let src := projectionSource p.val
    src.1 < 8 ∧ src.2 < 34 ∧ projectionAddress src.1 src.2 = p.val := by decide

-- The four writers are lanes 0, 4, 8 and 12. Butterfly distances
-- 1, 2 and 16 pair adjacent groups, then halves, then whole banks.
-- The statement is valid even for a nonassociative, rounded add.
theorem projectionFold {A : Type} (add : A → A → A) (values : Nat → A)
    (r : Nat) (hr : r < 4) :
    let exchange := fun (xs : Nat → A) (d i : Nat) => add (xs i) (xs (i ^^^ d))
    let bank := fun i => add (add (values i) (values (i + 1)))
                             (add (values (i + 2)) (values (i + 3)))
    exchange (exchange (exchange values 1) 2) 16 (4 * r) =
      add (bank (4 * r)) (bank (4 * r + 16)) := by
  have rows : r = 0 ∨ r = 1 ∨ r = 2 ∨ r = 3 := by omega
  rcases rows with rfl | rfl | rfl | rfl <;> rfl

-- A partial sum of any subset of a 32-column block also fits in i32.
-- The largest E2M1 magnitude, counted in half units, is 12.
theorem expertBound (pairs : List (Int × Int))
    (bytes : ∀ p ∈ pairs, p.1.natAbs ≤ 12 ∧ p.2.natAbs ≤ 128)
    (width : pairs.length ≤ 32) :
    (dot pairs).natAbs ≤ 49152 := by
  have bound := dotBound 12 pairs bytes
  omega

-- Each 544-byte tile has 32 exponent bytes followed by 32 packed rows
-- of 16 bytes. Each of the eight rows has four blocks in this tile.
theorem expertAddresses (b r lane byte : Nat)
    (hb : b < 4) (hr : r < 8) (hl : lane < 4) (hc : byte < 4) :
    let e := 8 * b + r
    let p := 32 + 128 * b + 16 * r + 4 * lane + byte
    e < 32 ∧ 32 ≤ p ∧ p < 544 ∧
      e / 8 = b ∧ e % 8 = r ∧
      (p - 32) / 128 = b ∧ (p - 32) % 128 / 16 = r ∧
      p % 16 / 4 = lane ∧ p % 4 = byte := by
  dsimp
  omega

-- Each source payload byte holds the low and high codes of two
-- columns 16 apart. A packed lane consumes four low then four high.
theorem expertCodes (i half : Nat) (hi : i < 16) (hh : half < 2) :
    let lane := i / 4
    let byte := i % 4 / 2 + 2 * half
    let nibble := i % 2
    lane < 4 ∧ byte < 4 ∧ nibble < 2 ∧
      4 * lane + 2 * (byte % 2) + nibble = i ∧ byte / 2 = half ∧
      2 * byte + nibble = 4 * half + i % 4 := by
  dsimp
  omega

-- A separate accumulator for each job preserves each ordered fold,
-- even when the shared weights feed a group of more than two jobs.
-- One step can include the rounding of an adjacent pair of blocks.
theorem groupedWeights {S W I : Type} (step : I → S → W → S)
    (s : I → S) (weights : List W) (slot : I) :
    weights.foldl (fun acc w i => step i (acc i) w) s slot =
      weights.foldl (step slot) (s slot) := by
  induction weights generalizing s with
  | nil => rfl
  | cons w ws ih =>
    simp only [List.foldl_cons]
    exact ih (fun i => step i (s i) w)

-- Each accumulator sees its inputs in the same block order when two
-- products share a weight load. The state may contain separate even
-- and odd banks. No reassociation or distributivity is assumed.
theorem sharedWeights {S W X : Type} (step : S → W → X → S)
    (a b : S) (blocks : List (W × X × X)) :
    blocks.foldl (fun p block =>
      (step p.1 block.1 block.2.1, step p.2 block.1 block.2.2)) (a, b) =
    (blocks.foldl (fun s block => step s block.1 block.2.1) a,
     blocks.foldl (fun s block => step s block.1 block.2.2) b) := by
  induction blocks generalizing a b with
  | nil => rfl
  | cons block rest ih => simp only [List.foldl_cons, ih]

-- An expert pair shares weights while retaining distinct destination
-- slots. The original token and rank still determine the input.
theorem pairedSlots {W X Y : Type} (weights : Nat → W) (expert : Nat → Nat)
    (input : Nat → X) (run : W → X → Y) (a b : Nat) (same : expert a = expert b) :
    let w := weights (expert a)
    [(a, run w (input a)), (b, run w (input b))] =
      [a, b].map (fun i => (i, run (weights (expert i)) (input i))) := by
  simp [same]

-- One immutable batch, one representation. The projections may have
-- different output widths, but all require the same prepared input.
theorem sharedInput {X P K W Y : Type} (prepare : K → X → P) (apply : W → P → Y)
    (format : W → K) (matrices : List W) (encoding : K) (x : X)
    (compatible : ∀ m ∈ matrices, format m = encoding) :
    let packed := prepare encoding x
    matrices.map (fun m => apply m packed) =
      matrices.map (fun m => apply m (prepare (format m) x)) := by
  apply List.map_congr_left
  intro m hm
  rw [compatible m hm]

-- A cached value belongs to an immutable tensor. If each read of
-- that tensor returns this value, sharing it preserves the entire
-- sequence of updates, including any history in the accumulator.
theorem cachedWeights {S T W : Type} (read : T → W) (cached : W)
    (step : W → S → T → S) (initial : S) (tokens : List T)
    (same : ∀ t ∈ tokens, read t = cached) :
    tokens.foldl (fun s t => step (read t) s t) initial =
      tokens.foldl (step cached) initial := by
  induction tokens generalizing initial with
  | nil => rfl
  | cons t ts ih =>
    rw [List.foldl_cons, List.foldl_cons, same t (by simp)]
    exact ih _ (fun x hx => same x (by simp [hx]))

-- A four-wide calculation may handle exceptional inputs one at a time.
-- Agreement within each group suffices to preserve every output position
-- across the vector prefix and scalar tail.
theorem vectorOrder {X Y : Type} (scalar : X → Y) (vector : List X → List Y)
    (groups : List (List X)) (tail : List X)
    (full : ∀ g ∈ groups, g.length = 4)
    (exactGroup : ∀ g : List X, g.length = 4 → vector g = g.map scalar) :
    (groups.map vector).flatten ++ tail.map scalar =
      (groups.flatten ++ tail).map scalar := by
  induction groups with
  | nil => rfl
  | cons g gs ih =>
    have next := ih (fun x hx => full x (by simp [hx]))
    rw [List.map_cons, List.flatten_cons, List.flatten_cons,
      List.append_assoc, next, exactGroup g (full g (by simp)), List.append_assoc,
      ← List.map_append]

-- Dispatch may permute expert work, but each row must be scattered back
-- to its original slot before folding. The fold need not be associative.
theorem regrouped {S T : Type} (combine : S → T → S) (s : S)
    (row : List Nat) (before after : Nat → T)
    (exactSlots : ∀ i ∈ row, after i = before i) :
    (row.map after).foldl combine s = (row.map before).foldl combine s := by
  rw [List.map_congr_left exactSlots]

-- No row in a grouped projection receives a later token's attention state.
theorem causal {T : Type} (past batch future : List T) :
    (past ++ (batch ++ future)).take (past.length + batch.length) = past ++ batch := by
  rw [← List.append_assoc, ← List.length_append, List.take_left]

-- Scan the visible positions in increasing order after choosing them by
-- score. Two rankings with the same membership on this prefix have exactly
-- the same ordered inputs, even if the backing cache has later rows.
def chronological (seen : Nat) (kept : List Nat) : List Nat :=
  (List.range seen).filter (fun i => kept.contains i)

theorem chronologicalSelection (seen : Nat) (a b : List Nat)
    (same : ∀ i < seen, i ∈ a ↔ i ∈ b) :
    chronological seen a = chronological seen b ∧
      ∀ i ∈ chronological seen a, i < seen ∧ i ∈ a := by
  constructor
  · apply List.filter_congr
    intro i hi
    simp [same i (List.mem_range.mp hi)]
  · simp [chronological]

-- Reproduce the sixteen-lane tree without assuming associative addition.
-- foldl updates one bank entry at a time. A lane running independently
-- must see exactly its subsequence, in chronological rank order.
private def tree {S : Type} (add : S → S → S) (lane : Nat → S) : S :=
  let eight := fun i => add (lane i) (lane (i + 8))
  let four := fun i => add (eight i) (eight (i + 4))
  add (add (four 0) (four 1)) (add (four 2) (four 3))

private def updateLane {S T : Type} (step : S → T → S)
    (bank : Nat → S) (item : T × Nat) (i : Nat) : S :=
  if item.2 % 16 = i then step (bank i) item.1 else bank i

private theorem independentLane {S T : Type} (step : S → T → S)
    (xs : List (T × Nat)) (bank : Nat → S) (i : Nat) :
    xs.foldl (updateLane step) bank i =
      (xs.filter (fun p => p.2 % 16 == i)).foldl (fun s p => step s p.1) (bank i) := by
  induction xs generalizing bank with
  | nil => rfl
  | cons p ps ih =>
    rw [List.foldl_cons, ih]
    by_cases chosen : p.2 % 16 = i <;> simp [chosen, updateLane]

theorem orderedLanes {S T : Type} (step : S → T → S) (add : S → S → S)
    (zero : S) (rows : List T) :
    tree add (rows.zipIdx.foldl (updateLane step) (fun _ => zero)) =
      tree add (fun i => (rows.zipIdx.filter (fun p => p.2 % 16 == i)).foldl
        (fun s p => step s p.1) zero) := by
  apply congrArg (tree add)
  exact funext (independentLane step rows.zipIdx (fun _ => zero))

-- A block owns eight rows of 128 cells. Sixteen threads per row each
-- carry eight cells, with no shared destinations or gaps.
theorem recurrentPartition (cell : Nat) (bound : cell < 8 * 128) :
    ∃ thread slot : Nat, thread < 128 ∧ slot < 8 ∧
      cell = 128 * (thread / 16) + thread % 16 + 16 * slot ∧
      ∀ t s : Nat, t < 128 → s < 8 →
        cell = 128 * (t / 16) + t % 16 + 16 * s → t = thread ∧ s = slot := by
  refine ⟨16 * (cell / 128) + cell % 16, cell % 128 / 16, by omega, by omega, by omega, ?_⟩
  intro t s ht hs eq
  omega

-- Running each row through decay and all corrections before reading
-- it gives the same stored state and query as updating all rows in
-- lockstep and then reading them.
theorem recurrentRows {S C Q : Type} (decay : Nat → S → S)
    (step : Nat → S → C → S) (query : Nat → S → Q) (state : Nat → S)
    (writes : List C) (row : Nat) :
    let initial := fun i => decay i (state i)
    let rows := writes.foldl (fun rows c i => step i (rows i) c) initial
    let localRow := writes.foldl (step row) (initial row)
    (rows row, query row (rows row)) = (localRow, query row localRow) := by
  dsimp only
  rw [groupedWeights]

-- Keep every query result as well as the final state. A last-state
-- comparison alone cannot detect a misplaced intermediate output.
private def scan {S X Y : Type} (step : S → X → S × Y) (s : S) :
    List X → S × List Y
  | [] => (s, [])
  | x :: xs =>
    let first := step s x
    let rest := scan step first.1 xs
    (rest.1, first.2 :: rest.2)

-- Preparation can depend on earlier convolution history, but cannot
-- observe the evolving memory. This is the condition needed to stage
-- the entire batch before the first memory update.
theorem recurrentBatch {H S X I Y : Type}
    (prepare : H → X → H × I) (update : S → I → S × Y)
    (history : H) (memory : S) (tokens : List X) :
    scan (fun (state : H × S) token =>
      let x := prepare state.1 token
      let y := update state.2 x.2
      ((x.1, y.1), y.2)) (history, memory) tokens =
    (let ready := scan prepare history tokens
     let result := scan update memory ready.2
     ((ready.1, result.1), result.2)) := by
  induction tokens generalizing history memory with
  | nil => rfl
  | cons t ts ih =>
    dsimp only [scan]
    rw [ih]

-- A row held in registers for the entire sequence receives the same
-- inputs in the same order as a row stored back after every token.
theorem recurrentSequence {S X Y : Type} (step : Nat → S → X → S × Y)
    (memory : Nat → S) (tokens : List X) (row : Nat) :
    let all := scan (fun (state : Nat → S) t =>
      (fun i => (step i (state i) t).1, fun i => (step i (state i) t).2)) memory tokens
    (all.1 row, all.2.map (fun outputs => outputs row)) =
      scan (step row) (memory row) tokens := by
  induction tokens generalizing memory with
  | nil => rfl
  | cons t ts ih =>
    have next := ih (fun i => (step i (memory i) t).1)
    dsimp only [scan, List.map_cons] at next ⊢
    exact congrArg (fun rest : S × List Y =>
      (rest.1, (step row (memory row) t).2 :: rest.2)) next

-- The benchmark supplies a fixed token per decode call. A reply never
-- selects the next input. Record the logical context *after* each call.
def forced (held : List Nat) (reply : List Nat → Nat) :
    List Nat → List (List Nat × Nat)
  | [] => []
  | t :: rest =>
    let next := held ++ [t]
    (next, reply next) :: forced next reply rest

theorem sameInputs (left right : List Nat → Nat) (prompt ids : List Nat) :
    (forced prompt left ids).map Prod.fst =
    (forced prompt right ids).map Prod.fst := by
  induction ids generalizing prompt with
  | nil => rfl
  | cons t rest ih => simp [forced, ih]

-- Even if the implementation rebuilds from position zero, the retained
-- tokens are exactly the declared prefix of the prompt, with no decode
-- tokens left over. Report only the supplied suffix as new work.
theorem benchmarkRewind (prompt ids suffix : List Nat) (keep : Nat)
    (inside : keep ≤ prompt.length) :
    let rebuilt := (prompt ++ ids).take keep ++ suffix
    rebuilt = prompt.take keep ++ suffix ∧ rebuilt.length = keep + suffix.length := by
  dsimp only
  rw [List.take_append_of_le_length inside]
  simp [List.length_take, Nat.min_eq_left inside]

-- A warmup can be arbitrarily fast or slow. Each measured row must
-- account for all three phases, and exactly three such rows are needed.
structure Timing where
  prompt : Nat
  decode : Nat
  rewind : Nat

def measured (t : Timing) : Prop :=
  0 < t.prompt ∧ 0 < t.decode ∧ 0 < t.rewind

theorem benchmarkCoverage (warmup : Timing) (rows : List Timing) :
    covers measured 3 ((warmup :: rows).drop 1) ↔
    rows.length = 3 ∧ ∀ r ∈ rows, measured r := by
  exact coverage measured 3 rows

-- A transfer charges each accepted declaration before the next one.
-- The stream separately verifies that the declared bytes actually arrive.
def fits : Nat → List Nat → Prop
  | _, [] => True
  | remaining, n :: rest => 0 < n ∧ n ≤ remaining ∧ fits (remaining - n) rest

theorem stagingBound (limit : Nat) (parts : List Nat) :
    fits limit parts ↔ parts.sum ≤ limit ∧ ∀ n ∈ parts, 0 < n := by
  induction parts generalizing limit with
  | nil => simp [fits]
  | cons n rest ih =>
    simp only [fits, ih, List.sum_cons, List.forall_mem_cons]
    constructor
    · rintro ⟨hn, hl, hs, hr⟩
      exact ⟨by omega, hn, hr⟩
    · rintro ⟨hs, hn, hr⟩
      exact ⟨hn, by omega, by omega, hr⟩

end Fidelity
