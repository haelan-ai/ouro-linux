-- SPDX-License-Identifier: MPL-2.0

/- The comparison encodes subjects and versions as numbers. The host
   must give distinct record addresses distinct identities. -/
namespace Foundation
abbrev Key := Nat × Nat
end Foundation
