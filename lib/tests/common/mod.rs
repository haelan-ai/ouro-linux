// SPDX-License-Identifier: MPL-2.0

use ouro::{Change, Engine, Identity, Right, VerifiedImage};

// Known SHA-256 of an empty byte string. No filesystem or compiler input
// changes the identity of this fixture.
pub const DIGEST: [u8; 32] = [
    0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f, 0xb9, 0x24,
    0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b, 0x78, 0x52, 0xb8, 0x55,
];

pub fn start() -> (Engine, Identity) {
    Engine::bootstrap(VerifiedImage::check(b"", DIGEST).unwrap()).unwrap()
}

pub fn grant(engine: &mut Engine, owner: &Identity, actor: &Identity, right: Right) {
    engine
        .apply(&[owner], Change::Grant(actor.name().into(), right))
        .unwrap();
}
