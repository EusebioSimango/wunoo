//! What JavaScript there talks to is part of the system.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("ohos") {
        println!("cargo:rustc-link-lib=dylib=ace_napi.z");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
