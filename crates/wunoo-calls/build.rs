fn main() {
    println!("cargo:rerun-if-changed=calls.manifest");
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon_with_id("../../assets/wunoo.ico", "1")
        .set("ProductName", "Wunoo")
        .set("FileDescription", "Wunoo, for calls")
        .set("CompanyName", "Tnsor Labs, Lda")
        .set("LegalCopyright", "Copyright (C) 2026 Tnsor Labs, Lda. GPL-3.0")
        .set_manifest(include_str!("calls.manifest"))
        .compile()
        .expect("what Windows wants to know of it");
}
