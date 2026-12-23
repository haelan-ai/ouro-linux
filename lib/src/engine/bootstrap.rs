// SPDX-License-Identifier: MPL-2.0

//! Startup is an ordered sequence of ordinary changes. Its only special authority
//! comes from the host that measured and approved the release. No running
//! participant can submit with this origin.
use super::{Engine, Launch, Origin, Outcome, Release, State, VerifiedRelease};
use crate::{
    Address, Category, Change, Foundation, Identity, Record, Refusal, Right, Value, VerifiedImage,
    standard,
};
use std::collections::BTreeMap;

impl Engine {
    /// The host supplies the image evidence. The release installs the first
    /// vocabulary, rules and steward. No half-built engine escapes on failure.
    pub fn bootstrap(image: VerifiedImage) -> Result<(Self, Identity), Refusal> {
        // The standard-only release is entirely determined by the program.
        let plan = Release::default();
        let digest = plan.measure(&image);
        let Launch {
            engine, steward, ..
        } = Self::launch(VerifiedRelease {
            image,
            plan,
            digest,
        })?;
        Ok((engine, steward))
    }

    /// Install the standard library and host-approved additions in a
    /// private candidate state. No credentials escape a failed launch.
    pub fn launch(release: VerifiedRelease) -> Result<Launch, Refusal> {
        let VerifiedRelease {
            image,
            plan,
            digest,
        } = release;
        let library = standard::library();
        // 1. Begin with no records or credentials. Reserve precisely the
        // publishers present in the approved composition. A similarly named child
        // namespace is a separate publisher.
        let mut engine = Self {
            sequence: 0,
            state: State {
                release_publishers: library
                    .iter()
                    .chain(plan.libraries.iter().flatten())
                    .map(|d| d.key.namespace.clone())
                    .collect(),
                instance: std::sync::Arc::new(()),
                language: Foundation::empty(),
                records: Default::default(),
                requests: Default::default(),
                principals: Default::default(),
                protected: Default::default(),
                now: 0,
                revisions: Default::default(),
                history: Vec::new(),
                by_address: BTreeMap::new(),
            },
        };
        // 2. Identify the six governing rules in the standard vocabulary. A
        // library may describe local rules, but adding a description does not
        // change which laws this interpreter enforces.
        let laws = library
            .iter()
            .filter(|entry| matches!(entry.category, Category::Rule(_)))
            .map(|entry| entry.key.address())
            .collect::<Vec<_>>();
        // 3. Publish the seed first, then additions in release order. A missing
        // prerequisite fails the entire launch. No caller can access this
        // candidate until we return it.
        engine.submit(Origin::Release, Change::Publish(library))?;
        for terms in plan.libraries {
            engine.submit(Origin::Release, Change::Publish(terms))?;
        }
        for schema in standard::systems().into_iter().chain(plan.schemas) {
            engine.submit(Origin::Release, Change::Define(schema))?;
        }
        // 4. Snapshot the release inventory before adding systems. Terms added
        // later still get records of their own. They cannot rewrite what the
        // release contained at startup.
        let definitions = engine.state.records.keys().cloned().collect::<Vec<_>>();
        let describe = |engine: &mut Self, record: Record| {
            let address = record.address.clone();
            engine.submit(Origin::Release, Change::put(record))?;
            Ok::<_, Refusal>(address)
        };
        // 5. Describe the program and its approved composition. The two digests
        // let an auditor distinguish different plans for the same executable.
        let image = describe(
            &mut engine,
            Record::new(Address::new(standard::MEASUREMENT, "engine"))
                .with("sha256", Value::Text(image.digest()))
                .with(
                    "composition",
                    Value::Text(digest.iter().map(|b| format!("{b:02x}")).collect()),
                ),
        )?;
        // 6. The Engine is a system with the Foundation, the Ring and the
        // measurement as members. The Ring points at the same six records already
        // held by the Foundation.
        let language = describe(
            &mut engine,
            standard::system(
                "foundation",
                "Describe systems using the release vocabulary.",
                definitions,
            ),
        )?;
        let ring = describe(
            &mut engine,
            standard::system("ring", "Govern changes under the six rules.", laws),
        )?;
        describe(
            &mut engine,
            standard::system(
                "engine",
                "Admit changes in order and record each decision.",
                [language, ring, image],
            ),
        )?;
        // 7. The first enrollment is the only steward. Its oversight of the
        // release inventory is expressed through ordinary reading grants.
        let Outcome::Enrolled(steward) =
            engine.submit(Origin::Release, Change::Enroll("steward".into()))?
        else {
            return Err(Refusal::InvalidPrincipal);
        };
        // The steward receives an explicit reading of the release. These
        // grants cover no future records and grant no permission to write.
        let mut grants = Vec::new();
        for (address, record) in engine.state.records.iter() {
            grants.push(Right::See(address.clone()));
            grants.push(Right::Inspect(address.clone()));
            grants.extend(
                record
                    .links()
                    .map(|to| Right::Link(address.clone(), to.clone())),
            );
        }
        for right in grants {
            engine.submit(Origin::Release, Change::Grant(steward.name().into(), right))?;
        }
        // 8. Apply the approved participant list last. A duplicate name or invalid
        // grant still fails startup without handing out any credentials.
        let mut participants = BTreeMap::new();
        for (name, rights) in plan.participants {
            // Only the first enrollment carries stewardship. The launch
            // plan records the cause of every ordinary grant separately.
            let Outcome::Enrolled(id) =
                engine.submit(Origin::Release, Change::Enroll(name.clone()))?
            else {
                return Err(Refusal::InvalidPrincipal);
            };
            for right in rights {
                engine.submit(Origin::Release, Change::Grant(name.clone(), right))?;
            }
            participants.insert(name, id);
        }
        Ok(Launch {
            engine,
            steward,
            participants,
        })
    }
}
