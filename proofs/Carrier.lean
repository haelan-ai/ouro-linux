-- SPDX-License-Identifier: MPL-2.0

import Meaning

namespace Replay.Carrier
open Meaning
def candidate : Rule := ⟨"carrier-lost.v1", ⟨"network.Link.v1.state.carrier", "network"⟩, "0", .direct "network.Reset.v1", "1", 20⟩
def signedRule : Rule := ⟨"carrier-lost.v1", ⟨"network.Link.v1.state.carrier", "network"⟩, "0", .direct "network.Reset.v1", "1", 20⟩
-- returned
theorem returned : let i : Input := ⟨"responder", "eth0", 10, (some ⟨⟨"network.Link.v1.state.carrier", "network"⟩, "eth0", "0", 10⟩), none, (some ⟨signedRule, "responder", "eth0", ["network.Reset.v1"]⟩)⟩
          decideRequest candidate i = some "network.Reset.v1" ∧ judge candidate i (some 12) (some ⟨⟨"network.Link.v1.state.carrier", "network"⟩, "eth0", "1", 32⟩) = .recovered := by decide +kernel
-- still-down
theorem still_down : let i : Input := ⟨"responder", "eth0", 10, (some ⟨⟨"network.Link.v1.state.carrier", "network"⟩, "eth0", "0", 10⟩), none, (some ⟨signedRule, "responder", "eth0", ["network.Reset.v1"]⟩)⟩
          decideRequest candidate i = some "network.Reset.v1" ∧ judge candidate i (some 12) (some ⟨⟨"network.Link.v1.state.carrier", "network"⟩, "eth0", "0", 32⟩) = .persists := by decide +kernel
-- late
theorem late : let i : Input := ⟨"responder", "eth0", 10, (some ⟨⟨"network.Link.v1.state.carrier", "network"⟩, "eth0", "0", 10⟩), none, (some ⟨signedRule, "responder", "eth0", ["network.Reset.v1"]⟩)⟩
          decideRequest candidate i = some "network.Reset.v1" ∧ judge candidate i (some 12) (some ⟨⟨"network.Link.v1.state.carrier", "network"⟩, "eth0", "1", 33⟩) = .unknown := by decide +kernel
-- silent
theorem silent : let i : Input := ⟨"responder", "eth0", 10, (some ⟨⟨"network.Link.v1.state.carrier", "network"⟩, "eth0", "0", 10⟩), none, (some ⟨signedRule, "responder", "eth0", ["network.Reset.v1"]⟩)⟩
          decideRequest candidate i = some "network.Reset.v1" ∧ judge candidate i (some 12) none = .unknown := by decide +kernel
-- already-up
theorem already_up : let i : Input := ⟨"responder", "eth0", 10, (some ⟨⟨"network.Link.v1.state.carrier", "network"⟩, "eth0", "1", 10⟩), none, (some ⟨signedRule, "responder", "eth0", ["network.Reset.v1"]⟩)⟩
          decideRequest candidate i = none ∧ judge candidate i none none = .unknown := by decide +kernel
-- different-link
theorem different_link : let i : Input := ⟨"responder", "eth0", 10, (some ⟨⟨"network.Link.v1.state.carrier", "network"⟩, "eth1", "0", 10⟩), none, (some ⟨signedRule, "responder", "eth0", ["network.Reset.v1"]⟩)⟩
          decideRequest candidate i = none ∧ judge candidate i none none = .unknown := by decide +kernel
-- grant-for-other-link
theorem grant_for_other_link : let i : Input := ⟨"responder", "eth0", 10, (some ⟨⟨"network.Link.v1.state.carrier", "network"⟩, "eth0", "0", 10⟩), none, (some ⟨signedRule, "responder", "eth1", ["network.Reset.v1"]⟩)⟩
          decideRequest candidate i = none ∧ judge candidate i none none = .unknown := by decide +kernel
-- no-reset-grant
theorem no_reset_grant : let i : Input := ⟨"responder", "eth0", 10, (some ⟨⟨"network.Link.v1.state.carrier", "network"⟩, "eth0", "0", 10⟩), none, none⟩
          decideRequest candidate i = none ∧ judge candidate i none none = .unknown := by decide +kernel
-- completion-missing
theorem completion_missing : let i : Input := ⟨"responder", "eth0", 10, (some ⟨⟨"network.Link.v1.state.carrier", "network"⟩, "eth0", "0", 10⟩), none, (some ⟨signedRule, "responder", "eth0", ["network.Reset.v1"]⟩)⟩
          decideRequest candidate i = some "network.Reset.v1" ∧ judge candidate i none (some ⟨⟨"network.Link.v1.state.carrier", "network"⟩, "eth0", "1", 32⟩) = .unknown := by decide +kernel
-- wrong-evidence
theorem wrong_evidence : let i : Input := ⟨"responder", "eth0", 10, (some ⟨⟨"network.Link.v1.state.carrier", "network"⟩, "eth0", "0", 10⟩), none, (some ⟨signedRule, "responder", "eth0", ["network.Reset.v1"]⟩)⟩
          decideRequest candidate i = some "network.Reset.v1" ∧ judge candidate i (some 12) (some ⟨⟨"network.Link.v1.state.carrier", "network"⟩, "eth1", "1", 31⟩) = .unknown := by decide +kernel
end Replay.Carrier
