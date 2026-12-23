// SPDX-License-Identifier: MPL-2.0

//! A morning in the greenhouse
//!
//! Run `make greenhouse` from `lib/`. Read `main` alongside
//! the output. Everything happens in memory. You need no equipment, and
//! the program never opens a physical valve.
//!
//! When you want to follow a step further, open the file with the same
//! name as the part before `::`. For example, `light::handoff` lives in
//! `light.rs`. The library itself starts at `src/lib.rs`.
mod evidence;
mod host;
mod light;
mod navigation;
mod orders;
mod recovery;
mod tray;
mod upgrade;
mod water;

use ouro::{
    Address, Change, Engine, Identity, Record, Refusal, Right, Schema, Shape, Value, standard,
};

const VALVE: &str = "garden.Valve.v1.configuration";

/// Imagine you're looking after a greenhouse. Sunflowers grow in one room
/// and orchids in another. The rooms share a water valve. Opening it for
/// the sunflowers also affects the orchids.
///
/// This morning the light meter in the sunflower room needs replacing.
/// Once the spare takes over, a delayed reading arrives from the original
/// meter. Which reading should you believe? Later the soil looks dry.
/// Does knowing that give you permission to open the shared valve?
///
/// Two people try to correct the same note about a tray of
/// orchids. What should a visitor see when nobody has checked the note
/// for a while? What should remain after the tray leaves?
///
/// That night the greenhouse loses power. Which of today's decisions
/// should survive? Follow the sunflower seeds through a restart.
///
/// As you follow the morning, watch who is allowed to report a
/// reading, who can see it and who can ask for the valve to open. Those
/// are three separate decisions.
///
/// Ouro keeps each piece of information in a record, a set of named
/// values at an address. Think of the last moisture reading or the
/// requested position of the valve. The part of Ouro that keeps those
/// records and considers changes to them is called the Engine.
///
/// The steward is the person in charge of permissions. The gardener
/// looks after the plants. A visitor gets a tour. Each person and each
/// instrument has a credential, a value they present to the Engine
/// so it can tell who is asking.
///
/// An unexpected refusal stops the example. When we expect a refusal,
/// we check the reason and keep going. Those checks are part of the story.
fn main() -> Result<(), Refusal> {
    // 1. Start the greenhouse. We call the code that starts Ouro the host.
    // Here it lives in host.rs. It checks which program we're running,
    // checks the declarations and hands back the Engine, the steward's
    // credential and credentials for two meters and two displays.
    let ouro::Launch {
        mut engine,
        steward,
        participants,
    } = host::start()?;

    // 2. Ask the Engine to describe itself. The first block of output
    // shows the language it uses (the Foundation), the rules it follows
    // (the Ring) and a fingerprint of the program. We use the steward's
    // credential because the steward has permission to read this inventory.
    let me = Address::new(standard::SYSTEM, "engine");
    host::show("Engine, read by the steward", &engine, &steward, &me);

    // 3. Enroll two people. Each receives a credential and starts with
    // no permission to read or change a record. An explicit permission
    // is called a grant. Watch the steward issue grants in the next steps.
    let gardener = engine.enroll(&steward, "gardener")?;
    let visitor = engine.enroll(&steward, "visitor")?;

    // 4. Only one meter may report light at a time. Each tries to take
    // that responsibility, called a writer claim. Follow the two attempts
    // and the delayed reading in light.rs.
    let light = light::handoff(
        &mut engine,
        &steward,
        &participants["primary"],
        &participants["spare"],
        &gardener,
        [&participants["display"], &participants["standby"]],
    )?;

    // 5. The grower adds a water sensor after startup. Follow install
    // below to see how the rooms, instruments and shared valve fit together.
    let garden = Greenhouse::install(&mut engine, &steward, &gardener, &visitor, light)?;

    // 6. Ask the same question twice with different credentials. The
    // visitor sees rooms. The gardener can also see equipment inside them.
    let house = &garden.house;
    host::show("Greenhouse, read by the visitor", &engine, &visitor, house);
    host::show(
        "Greenhouse, read by the gardener",
        &engine,
        &gardener,
        house,
    );

    // 7. Work from the gardener's actual view. A decision to water the
    // plants is a proposal. It acquires no authority from its evidence.
    evidence::investigate(&mut engine, &steward, &gardener, &garden.moisture)?;
    navigation::investigate(&mut engine, &steward, &gardener, &visitor, &garden)?;
    let view = engine.ring(&[&gardener]).view().below(house);
    let request = garden.decide(&view)?;

    // 8. A tray of orchids has moved. Follow the visitor's view as
    // the note changes, grows stale and leaves the greenhouse.
    tray::follow(&mut engine, &steward, &gardener, &visitor)?;

    // 9. Isolate the valve decisions. The steward can audit the requests
    // even when the gardener lacked permission to carry them out.
    let start = engine.history(&steward).unwrap().len();
    garden.exercise(&mut engine, &steward, &gardener, &request)?;
    host::audit(&engine.history(&steward).unwrap()[start..]);

    // 10. The last attempt was refused. Read the stored setting again
    // to check which request became the current value.
    let now = engine.ring(&[&gardener]).view();
    assert_eq!(now.get(&garden.valve).unwrap().fields(), &request.fields);
    navigation::review(&engine, &gardener, &garden);
    println!("\nThe last accepted request still stands. No physical valve was operated.");

    // 11. Two vent settings can succeed together. What happens if the
    // gardener asks for an inspection and the inspector never answers?
    let inspection = orders::inspect(&mut engine, &steward, &gardener)?;

    // 12. Hand over the whole greenhouse. The example drops this Engine
    // and starts another. Can the gardener use the old inspection receipt?
    recovery::overnight(engine, steward, gardener, visitor, inspection)
}

// These addresses let the example ask the Engine what is true now.
// The greenhouse itself lives in the records.
struct Greenhouse {
    house: Address,
    flowers: Address,
    orchids: Address,
    moisture: Address,
    valve: Address,
}

impl Greenhouse {
    fn install(
        engine: &mut Engine,
        steward: &Identity,
        gardener: &Identity,
        visitor: &Identity,
        light: Address,
    ) -> Result<Self, Refusal> {
        let moisture = water::observe(engine, steward, gardener, visitor)?;
        // A setting expresses what someone wants. It can be shared by
        // multiple authorized people, so this schema leaves claims off.
        let schema = Schema::new(VALVE, "Whether the shared valve should be open.")
            .field("open", Shape::Flag);
        engine.apply(&[steward], Change::Define(schema))?;
        let valve = Address::new(VALVE, "shared");
        // Both rooms point at the very same valve address. Building a
        // system record has no effect until its author submits it below.
        let flowers = standard::system(
            "sunflowers",
            "Keep the sunflowers watered.",
            [moisture.clone(), light.clone(), valve.clone()],
        );
        let orchids = standard::system("orchids", "Keep the orchids watered.", [valve.clone()]);
        let house = standard::system(
            "greenhouse",
            "Care for both rooms.",
            [flowers.address.clone(), orchids.address.clone()],
        );

        // The steward chooses each grant independently of the proposed links.
        let mut grant = |who: &Identity, right| give(engine, steward, who, right);
        grant(steward, Right::Operate(valve.clone()))?;
        for address in [&flowers.address, &orchids.address, &house.address] {
            grant(gardener, Right::Operate(address.clone()))?;
            for reader in [gardener, visitor] {
                grant(reader, Right::See(address.clone()))?;
                grant(reader, Right::Inspect(address.clone()))?;
            }
        }
        for room in [&flowers.address, &orchids.address] {
            for reader in [gardener, visitor] {
                grant(reader, Right::Link(house.address.clone(), room.clone()))?;
            }
            grant(gardener, Right::Link(room.clone(), valve.clone()))?;
        }
        grant(
            gardener,
            Right::Link(flowers.address.clone(), moisture.clone()),
        )?;
        grant(gardener, Right::Link(flowers.address.clone(), light))?;
        grant(gardener, Right::See(valve.clone()))?;
        grant(gardener, Right::Inspect(valve.clone()))?;
        // Publish the targets first. During admission every membership
        // must lead to a live record that the proposing writer can see.
        engine.apply(&[steward], Change::put(setting(&valve, false)))?;
        for record in [&flowers, &orchids, &house] {
            engine.apply(&[gardener], Change::put(record.clone()))?;
        }
        Ok(Self {
            house: house.address,
            flowers: flowers.address,
            orchids: orchids.address,
            moisture,
            valve,
        })
    }

    // A person chose this threshold for the simulation. The Engine has no
    // watering policy. A missing reading is never interpreted as zero.
    fn decide(&self, view: &ouro::View) -> Result<Record, Refusal> {
        let reading = view.get(&self.moisture).ok_or(Refusal::Denied)?;
        let Some(Value::Count(percent)) = reading.fields().get("percent") else {
            return Err(Refusal::InvalidRecord);
        };
        Ok(setting(&self.valve, *percent < 25))
    }

    fn exercise(
        &self,
        engine: &mut Engine,
        steward: &Identity,
        gardener: &Identity,
        request: &Record,
    ) -> Result<(), Refusal> {
        let control = Right::Operate(self.valve.clone());
        // Keep the proposal fixed and vary only the route and the grants.
        // This isolates the question of whether membership conveys control.
        let attempt = |engine: &mut Engine, via: Option<&Address>, record: &Record| {
            engine
                .apply(
                    &[gardener],
                    Change::Put {
                        record: record.clone(),
                        via: via.cloned(),
                    },
                )
                .map(|_| ())
        };
        let routes = [None, Some(&self.flowers), Some(&self.orchids)];
        for via in routes {
            assert_eq!(attempt(engine, via, request), Err(Refusal::Denied));
        }
        // All three routes just failed. Give one exact grant and try
        // those same routes again. All three should now succeed.
        give(engine, steward, gardener, control.clone())?;
        for via in routes {
            attempt(engine, via, request)?;
        }

        // Losing a path leaves the other path and the direct grant intact.
        let edge = Right::Link(self.flowers.clone(), self.valve.clone());
        engine.apply(&[steward], Change::Revoke(gardener.name().into(), edge))?;
        assert_eq!(
            attempt(engine, Some(&self.flowers), request),
            Err(Refusal::Denied)
        );
        attempt(engine, Some(&self.orchids), request)?;
        attempt(engine, None, request)?;

        // Losing control of the valve affects every path.
        engine.apply(&[steward], Change::Revoke(gardener.name().into(), control))?;
        for via in routes {
            assert_eq!(
                attempt(engine, via, &setting(&self.valve, false)),
                Err(Refusal::Denied)
            );
        }
        Ok(())
    }
}

fn setting(valve: &Address, open: bool) -> Record {
    Record::new(valve.clone()).with("open", Value::Flag(open))
}

fn give(engine: &mut Engine, owner: &Identity, to: &Identity, right: Right) -> Result<(), Refusal> {
    engine.apply(&[owner], Change::Grant(to.name().into(), right))?;
    Ok(())
}
