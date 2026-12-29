fn main() {
    println!("cargo:rerun-if-changed=../../assets");
    slint_build::compile("ui/main.slint").expect("compiling the interface");
    #[cfg(windows)]
    looks();
}

/// The icon of the program, and what Windows wants to know of it before it begins.
#[cfg(windows)]
fn looks() {
    winresource::WindowsResource::new()
        .set_icon_with_id("../../assets/wunoo.ico", "1")
        .set("ProductName", "Wunoo")
        .set("FileDescription", "Wunoo")
        .set("CompanyName", "Tnsor Labs, Lda")
        .set("LegalCopyright", "Copyright (C) 2026 Tnsor Labs, Lda. GPL-3.0")
        .set_manifest(include_str!("windows.manifest"))
        .compile()
        .expect("the icon and the rest of what Windows shows");
}
