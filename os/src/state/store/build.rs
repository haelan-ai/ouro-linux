// SPDX-License-Identifier: MPL-2.0

//! Generates the gRPC code from `proto/`, with the official `protoc`.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tonic_prost_build::configure().compile_protos(
        &[
            "proto/store.proto",
            "proto/config.proto",
            "proto/node.proto",
            "proto/inference.proto",
            "proto/trust.proto",
            "proto/holder.proto",
        ],
        &["proto"],
    )?;
    Ok(())
}
