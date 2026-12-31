//! Lets the binaries find the shared speech libraries that Cargo places next to them.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
    println!("cargo::rustc-link-arg-examples=-Wl,-rpath,$ORIGIN");
}
