//! Compiles the vendored KUKSA databroker protos with `protox` (a pure-Rust protobuf compiler), so building the
//! gateway needs no system `protoc`.
fn main() {
    let proto_dir = "../../proto";
    let files = [format!("{proto_dir}/kuksa/val/v2/val.proto")];
    println!("cargo:rerun-if-changed={proto_dir}");
    let fds = protox::compile(&files, [proto_dir]).expect("kuksa protos compile");
    tonic_prost_build::configure()
        .build_server(false)
        .compile_fds(fds)
        .expect("kuksa client code generation");
}
