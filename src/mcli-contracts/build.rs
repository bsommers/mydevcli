//! Generates the gRPC types with a pure-Rust parser, so no `protoc` is needed.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = "../../contracts/proto";
    println!("cargo:rerun-if-changed={root}");
    let descriptors = protox::compile(
        [
            "mcli/mediation/v1/mediation.proto",
            "mcli/fds/v1/discovery.proto",
        ],
        [root],
    )?;
    tonic_prost_build::configure().compile_fds(descriptors)?;
    Ok(())
}
