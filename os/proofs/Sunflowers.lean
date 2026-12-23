-- SPDX-License-Identifier: MPL-2.0

import Meaning

namespace Replay.Sunflowers
open Meaning
def candidate : Rule := ⟨"sunflowers.v1", ⟨"level", "gauge"⟩, "low", .byContext ⟨"position", "stand"⟩ [("stationary", "refill"), ("moving", "warn")], "adequate", 20⟩
def signedRule : Rule := ⟨"sunflowers.v1", ⟨"level", "gauge"⟩, "low", .byContext ⟨"position", "stand"⟩ [("stationary", "refill"), ("moving", "warn")], "adequate", 20⟩
-- in-place
theorem in_place : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "vase", "stationary", 10⟩), (some ⟨signedRule, "caretaker", "vase", ["refill", "warn"]⟩)⟩
          decideRequest candidate i = some "refill" ∧ judge candidate i (some 11) (some ⟨⟨"level", "gauge"⟩, "vase", "adequate", 13⟩) = .recovered := by decide +kernel
-- moving
theorem moving : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "vase", "moving", 10⟩), (some ⟨signedRule, "caretaker", "vase", ["refill", "warn"]⟩)⟩
          decideRequest candidate i = some "warn" ∧ judge candidate i (some 11) (some ⟨⟨"level", "gauge"⟩, "vase", "low", 13⟩) = .persists := by decide +kernel
-- no-warning-grant
theorem no_warning_grant : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "vase", "moving", 10⟩), (some ⟨signedRule, "caretaker", "vase", ["refill"]⟩)⟩
          decideRequest candidate i = none ∧ judge candidate i none none = .unknown := by decide +kernel
-- missing
theorem missing : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), none, (some ⟨signedRule, "caretaker", "vase", ["refill", "warn"]⟩)⟩
          decideRequest candidate i = none ∧ judge candidate i none none = .unknown := by decide +kernel
-- unrecognized
theorem unrecognized : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "vase", "tilted", 10⟩), (some ⟨signedRule, "caretaker", "vase", ["refill", "warn"]⟩)⟩
          decideRequest candidate i = none ∧ judge candidate i none none = .unknown := by decide +kernel
-- stale
theorem stale : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "vase", "stationary", 9⟩), (some ⟨signedRule, "caretaker", "vase", ["refill"]⟩)⟩
          decideRequest candidate i = none ∧ judge candidate i none none = .unknown := by decide +kernel
-- another-vase
theorem another_vase : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "other", "stationary", 10⟩), (some ⟨signedRule, "caretaker", "vase", ["refill"]⟩)⟩
          decideRequest candidate i = none ∧ judge candidate i none none = .unknown := by decide +kernel
-- another-writer
theorem another_writer : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "visitor"⟩, "vase", "stationary", 10⟩), (some ⟨signedRule, "caretaker", "vase", ["refill"]⟩)⟩
          decideRequest candidate i = none ∧ judge candidate i none none = .unknown := by decide +kernel
-- revoked
theorem revoked : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "vase", "stationary", 10⟩), none⟩
          decideRequest candidate i = none ∧ judge candidate i none none = .unknown := by decide +kernel
-- different-actor
theorem different_actor : let i : Input := ⟨"visitor", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "vase", "stationary", 10⟩), (some ⟨signedRule, "caretaker", "vase", ["refill"]⟩)⟩
          decideRequest candidate i = none ∧ judge candidate i none none = .unknown := by decide +kernel
-- wrong-target
theorem wrong_target : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "vase", "stationary", 10⟩), (some ⟨signedRule, "caretaker", "other", ["refill"]⟩)⟩
          decideRequest candidate i = none ∧ judge candidate i none none = .unknown := by decide +kernel
-- silent
theorem silent : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "vase", "stationary", 10⟩), (some ⟨signedRule, "caretaker", "vase", ["refill"]⟩)⟩
          decideRequest candidate i = some "refill" ∧ judge candidate i (some 11) none = .unknown := by decide +kernel
-- too-early
theorem too_early : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "vase", "stationary", 10⟩), (some ⟨signedRule, "caretaker", "vase", ["refill"]⟩)⟩
          decideRequest candidate i = some "refill" ∧ judge candidate i (some 11) (some ⟨⟨"level", "gauge"⟩, "vase", "adequate", 11⟩) = .unknown := by decide +kernel
-- last-second
theorem last_second : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "vase", "stationary", 10⟩), (some ⟨signedRule, "caretaker", "vase", ["refill"]⟩)⟩
          decideRequest candidate i = some "refill" ∧ judge candidate i (some 11) (some ⟨⟨"level", "gauge"⟩, "vase", "adequate", 31⟩) = .recovered := by decide +kernel
-- too-late
theorem too_late : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "vase", "stationary", 10⟩), (some ⟨signedRule, "caretaker", "vase", ["refill"]⟩)⟩
          decideRequest candidate i = some "refill" ∧ judge candidate i (some 11) (some ⟨⟨"level", "gauge"⟩, "vase", "adequate", 32⟩) = .unknown := by decide +kernel
-- self-report
theorem self_report : let i : Input := ⟨"caretaker", "vase", 10, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 10⟩), (some ⟨⟨"position", "stand"⟩, "vase", "stationary", 10⟩), (some ⟨signedRule, "caretaker", "vase", ["refill"]⟩)⟩
          decideRequest candidate i = some "refill" ∧ judge candidate i (some 11) (some ⟨⟨"level", "caretaker"⟩, "vase", "adequate", 12⟩) = .unknown := by decide +kernel
-- returned
theorem returned : let i : Input := ⟨"caretaker", "vase", 40, (some ⟨⟨"level", "gauge"⟩, "vase", "low", 40⟩), (some ⟨⟨"position", "stand"⟩, "vase", "stationary", 40⟩), (some ⟨signedRule, "caretaker", "vase", ["refill"]⟩)⟩
          decideRequest candidate i = some "refill" ∧ judge candidate i (some 41) (some ⟨⟨"level", "gauge"⟩, "vase", "adequate", 42⟩) = .recovered := by decide +kernel
end Replay.Sunflowers
