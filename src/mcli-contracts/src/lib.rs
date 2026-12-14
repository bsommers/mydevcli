//! Contract types and validation. The files under `contracts/` are the source;
//! these types follow them and a test fails when the two drift.

mod compat;
mod document;
mod pack;
mod registry;
mod types;
mod wire;

pub use compat::breaking_changes;
pub use document::{
    decode, inspect, parse, read_limited, Fault, Kind, MAX_DEPTH, MAX_DOCUMENT_BYTES,
};
pub use registry::*;
pub use types::*;

/// Generated gRPC types for IF-04 and IF-11.
pub mod pb {
    pub mod google {
        pub mod rpc {
            tonic::include_proto!("google.rpc");
        }
    }
    pub mod mcli {
        pub mod mediation {
            pub mod v1 {
                tonic::include_proto!("mcli.mediation.v1");
            }
        }
        pub mod fds {
            pub mod v1 {
                tonic::include_proto!("mcli.fds.v1");
            }
        }
    }
}

/// The verdict a mediator's enum value stands for. Unspecified and unknown
/// values deny.
pub fn mediation_decision(wire: i32) -> mcli_core::Decision {
    use mcli_core::Decision;
    use pb::mcli::mediation::v1::mediation_response::Decision as Wire;
    match Wire::try_from(wire) {
        Ok(Wire::Allow) => Decision::Allow,
        Ok(Wire::Patch) => Decision::Patch,
        Ok(Wire::Deny) => Decision::Deny,
        Ok(Wire::Unspecified) | Err(_) => {
            tracing::warn!(value = wire, "no mediation decision; denying");
            Decision::Deny
        }
    }
}

#[cfg(test)]
mod tests;
