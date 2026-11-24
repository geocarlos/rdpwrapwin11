//! Pin the DLL's export table to rdpwrap.def (ServiceMain,
//! SvchostPushServiceGlobals only) via the MSVC linker.

fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rerun-if-changed=rdpwrap.def");
    println!("cargo:rustc-cdylib-link-arg=/DEF:{dir}\\rdpwrap.def");
}
