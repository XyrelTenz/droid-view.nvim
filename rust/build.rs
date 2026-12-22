fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto");
    // protox is a pure-Rust protobuf compiler, so no system `protoc` is needed.
    let fds = protox::compile(["proto/emulator_controller.proto"], ["proto"])?;
    tonic_prost_build::configure()
        .build_server(false)
        .compile_fds(fds)?;
    Ok(())
}
