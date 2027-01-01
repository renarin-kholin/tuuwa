//! Lets the binaries find the shared speech libraries that Cargo places next to them,
//! and gives the Windows program its icon.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let origin = match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("linux") => "$ORIGIN",
        Ok("macos") => "@loader_path",
        // Windows looks next to the program anyway.
        Ok("windows") => return add_icon(),
        _ => return,
    };
    println!("cargo::rustc-link-arg-bins=-Wl,-rpath,{origin}");
    println!("cargo::rustc-link-arg-examples=-Wl,-rpath,{origin}");
}

fn add_icon() {
    println!("cargo::rerun-if-changed=assets/icon.ico");
    winresource::WindowsResource::new()
        .set_icon("assets/icon.ico")
        .compile()
        .expect("could not add the icon");
}
