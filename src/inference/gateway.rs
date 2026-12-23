// SPDX-License-Identifier: MPL-2.0

//! Model execution is an optional responsibility of the node. The build
//! checks that boot and state continue to stand without inference.
//!
//! Start at service/src/main.rs for a generation request. The libraries in
//! lib/ read a model, tokenize input and execute its layers. The helper in
//! cuda/gpu/src/main.rs receives only the work sent over the offload
//! protocol. The image contains that helper only with the CUDA extension.
//!
//! The gateway currently exposes no shared operations to other packages.
