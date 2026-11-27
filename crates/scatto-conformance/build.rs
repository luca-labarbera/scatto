use std::env;

fn main() {
    let target = env::var("TARGET").expect("Cargo must provide TARGET to the build script");
    println!("cargo:rustc-env=SCATTO_CONFORMANCE_TARGET={target}");
    println!("cargo:rerun-if-changed=build.rs");
}
