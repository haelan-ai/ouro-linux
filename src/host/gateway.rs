// SPDX-License-Identifier: MPL-2.0

//! Start at client/src/lib.rs for the operations that depend on the Linux
//! installation. The command-line application, desktop and build tools
//! can all use them. The executable lives in the adjacent ouro-cli checkout.
//!
//! A client can depend on the layers that describe, build and run a node.
//! Those layers never depend on a client. The host library also builds
//! without the command parser. Run `make layers` to check both boundaries.
//!
//! The gateway contains no application code. erofs writes
//! the read-only filesystem used when packaging an extension.
