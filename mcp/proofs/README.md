# What can a caller ask Ouro to do?

[ReadOnly.lean](ReadOnly.lean) models a session after message decoding.
The launcher chooses one source and principal. The caller can select a
read within that binding. A document retrieved by a read is data, never
an event in the session.

* `fixedSource` preserves the host's binding across any list of events.
* `recallBinding` shows that a recall call after any number of protocol
  events still uses the original source and principal. Only the node
  can choose and operate a live encoder.
* `initialSilence` and `noUnknownRead` rule out reads before the handshake
  or under an undeclared tool name. `authorizedSurface` proves that every
  issued operation is a valid call in the chosen backend's read catalog.
  No operation grants write or execution authority. An opted-in reader
  needs its own existing execution grant to use the encoder.
* `reachable` proves the converse for each catalog entry. After both
  handshake messages, a valid call reaches its declared read. The store
  still determines whether that read can return data.
* `freshSource`, `stale` and `revoked` cover following a versioned node hit.
  Disclosure requires a fresh, permitted result at the same scoped key
  and revision. A live revision pins the version. A retained revision
  pins the change, digest, section and set-aside status. A missing or
  inaccessible result supplies no body.

Run `LEAN_NUM_THREADS=1 make -j1 proofs` from the project root. The check
compiles the model, replays its kernel declarations and [audits](Audit.lean)
the axioms. [Cases.lean](Cases.lean) exports the archive and node tool
names as tab-separated rows. Run `make -j1 compare` to compare these rows
with the sorted names advertised by both Rust tool catalogs. This check
also requires read-only tool annotations and closed argument schemas.

This is a specification of dispatch and versioned disclosure. It assumes
decoded events, argument validation and a fresh authorized source read.
The reader must check active phase and exclude empty and masked values.
The [index proofs](../../lib/proofs/Client/Recall.lean) describe how
that reader's disclosed fields determine ranking inputs.
An initial live lookup without a pinned version can read the current row.
An archive is a fixed local projection and cannot reflect later changes in
node access. The proofs do not verify Rust, client credentials, networking,
the integrity of an archive or how a model interprets retrieved text.
