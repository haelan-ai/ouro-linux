// SPDX-License-Identifier: MPL-2.0

//! A route tells a visitor where to knock. A receipt says who accepted
//! the work and which piece of work to ask about. The route can change
//! without changing either of those answers.
//!
//! The host authenticates the peer and identifies each session. This
//! module checks equality of the evidence it supplies. It cannot turn a
//! name, a signature supplied by a stranger or a receipt into a grant.

use std::sync::OnceLock;

/// A transport can share its session evidence among several readers.
/// The first successful binding lasts for the lifetime of that transport.
/// An explicit reconnect starts with a new binding.
#[derive(Debug, Eq, PartialEq)]
pub struct Session<S>(OnceLock<S>);

impl<S> Default for Session<S> {
    fn default() -> Self {
        Self(OnceLock::new())
    }
}

impl<S: Eq> Session<S> {
    /// Rechecking the same evidence is harmless. A replacement must
    /// establish its own connection, even if it reaches the same peer.
    pub fn bind(&self, evidence: S) -> bool {
        match self.0.set(evidence) {
            Ok(()) => true,
            Err(other) => self.get() == Some(&other),
        }
    }

    /// The peer and session are published together in a single value.
    pub fn get(&self) -> Option<&S> {
        self.0.get()
    }
}

/// Agreement between an expected peer and evidence from this session.
/// The host remains responsible for authenticating that evidence.
pub struct Connection<P, S> {
    peer: P,
    session: S,
}

/// A description of one accepted request. The peer can outlive the Engine,
/// and a request key can outlive an admission. Check all three separately.
/// The client that uses this value still has to present its own credentials.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Continuity<P, E, W> {
    peer: P,
    engine: E,
    work: W,
}

impl<P: Clone + Eq, S: Clone + Eq> Connection<P, S> {
    /// The authenticated destination of this session. A staged transfer
    /// belongs to that destination even after a reconnect.
    pub fn peer(&self) -> &P {
        &self.peer
    }

    /// The peer must be the one we intended to reach. Evidence from a
    /// previous session says nothing about the current one.
    pub fn verify(expected: &P, current: &S, evidence: Option<(&P, &S)>) -> Option<Self> {
        let (peer, session) = evidence?;
        (peer == expected && session == current).then(|| Self {
            peer: peer.clone(),
            session: session.clone(),
        })
    }

    /// Evidence used by operations that must stay on one session.
    pub fn session(&self) -> &S {
        &self.session
    }

    /// After acceptance, remember the issuing Engine and its exact work.
    /// The session is deliberately absent so a fresh connection can follow it.
    pub fn bind<E, W>(&self, engine: E, work: W) -> Continuity<P, E, W> {
        Continuity {
            peer: self.peer.clone(),
            engine,
            work,
        }
    }

    /// Does the current peer still recognize that particular admission?
    /// Disclosure of the associated records is a separate decision.
    pub fn continues<E: Eq, W: Eq>(
        &self,
        receipt: &Continuity<P, E, W>,
        engine: &E,
        work: &W,
    ) -> bool {
        self.peer == receipt.peer && receipt.matches(engine, work)
    }
}

impl<P, E, W> Continuity<P, E, W> {
    /// The identity to authenticate before sending the next query.
    pub fn peer(&self) -> &P {
        &self.peer
    }
    /// The Engine that held the reservation.
    pub fn engine(&self) -> &E {
        &self.engine
    }
    /// Include both the key and its admission identity here.
    pub fn work(&self) -> &W {
        &self.work
    }

    /// A server already knows its own identity. It must check the two
    /// remaining values while it still holds the reservation.
    pub fn matches(&self, engine: &E, work: &W) -> bool
    where
        E: Eq,
        W: Eq,
    {
        &self.engine == engine && &self.work == work
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn competing_sessions_cannot_both_own_one_transport() {
        let session = Session::default();
        std::thread::scope(|scope| {
            let a = scope.spawn(|| session.bind(1));
            let b = scope.spawn(|| session.bind(2));
            assert_ne!(a.join().unwrap(), b.join().unwrap());
        });
        let first = *session.get().unwrap();
        assert!(session.bind(first));
        assert!(!session.bind(3));
        assert_eq!(session.get(), Some(&first));
    }

    #[test]
    fn a_new_session_can_follow_the_work_only_on_the_right_peer() {
        let peer = ("orchard", "east");
        let original = Connection::verify(&peer, &1, Some((&peer, &1))).unwrap();
        let receipt = original.bind(3, ("water", 7));
        let fresh = Connection::verify(&peer, &2, Some((&peer, &2))).unwrap();
        assert!(fresh.continues(&receipt, &3, &("water", 7)));
        let other = ("farm", "east");
        let different = Connection::verify(&other, &2, Some((&other, &2))).unwrap();
        assert!(!different.continues(&receipt, &3, &("water", 7)));
        assert!(
            Connection::verify(receipt.peer(), &2, Some((&peer, original.session()))).is_none()
        );
    }
}
