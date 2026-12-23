// SPDX-License-Identifier: MPL-2.0

//! One person tries to change a setting twice. Did the first attempt take effect?
//! If a grant disappears between the two, can the second still succeed? Compare
//! with proofs/Cases/Engine.lean.
use super::{NODE, grant, part, setup};
use ouro::{Address, Change, Right, Value};

pub fn compare() {
    println!("grant\tlink\troute\tvalid\trevoke\tfirst\tsecond\tvalue\tdecisions");
    // 1. Five independent yes-or-no decisions give 32 cases. Each row gets fresh
    // records and credentials.
    for mask in 0u8..32 {
        let [permitted, link, route, valid, revoke] = [1, 2, 4, 8, 16].map(|bit| mask & bit != 0);
        let keys = ["root", "target"].map(|id| Address::new(NODE, id));
        let [root, target] = keys.each_ref();
        let (mut engine, owner) = setup(&keys);
        let actor = engine.enroll(&owner, "actor").unwrap();
        engine
            .apply(
                &[&owner],
                Change::put(part(root, vec![target.clone()], Value::Flag(false))),
            )
            .unwrap();
        // 2. Keep reading permissions constant. Vary the target operation grant
        // independently from the link needed to reach it through the root.
        for right in [
            Right::See(root.clone()),
            Right::See(target.clone()),
            Right::Inspect(target.clone()),
            Right::Operate(root.clone()),
        ] {
            grant(&mut engine, &owner, &actor, right);
        }
        let operation = Right::Operate(target.clone());
        if permitted {
            grant(&mut engine, &owner, &actor, operation.clone());
        }
        if link {
            grant(
                &mut engine,
                &owner,
                &actor,
                Right::Link(root.clone(), target.clone()),
            );
        }
        // 3. Skip the setup events in the count. A text string that looks like a
        // Boolean deliberately tests whether the schema checks the shape.
        let start = engine.history(&owner).unwrap().len();
        let put = |report| Change::Put {
            record: part(target, vec![], report),
            via: route.then(|| root.clone()),
        };
        let proposed = if valid {
            Value::Flag(true)
        } else {
            Value::Text("true".into())
        };
        let first = engine.apply(&[&actor], put(proposed)).is_ok();
        if revoke {
            engine
                .apply(&[&owner], Change::Revoke(actor.name().into(), operation))
                .unwrap();
        }
        // 4. Try a valid proposal after the optional withdrawal. Inspect the
        // stored value independently. A refusal must leave the prior value alone.
        let second = engine.apply(&[&actor], put(Value::Flag(false))).is_ok();
        let view = engine.ring(&[&actor]).view();
        let Value::Flag(value) = view.get(target).unwrap().fields()["report"] else {
            panic!("bad report")
        };
        // 5. Include both attempted writes, even when neither succeeded. The
        // withdrawal is an administrative event and has its own journal entry.
        let decisions = engine.history(&owner).unwrap()[start..]
            .iter()
            .filter(|e| matches!(e.change, Change::Put { .. }))
            .count();
        println!(
            "{permitted}\t{link}\t{route}\t{valid}\t{revoke}\t{first}\t{second}\t{value}\t{decisions}"
        );
    }
}
