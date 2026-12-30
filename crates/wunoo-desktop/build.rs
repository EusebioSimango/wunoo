fn main() {
    println!("cargo:rerun-if-changed=../../assets");
    println!("cargo:rerun-if-changed=../../lang");
    // The words of `lang/`, where the compiler of the interface looks for them.
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo says that")).join("lang");
    for f in std::fs::read_dir("../../lang").expect("the words are missing").flatten() {
        let (name, at) = (f.file_name(), f.path());
        let Some(short) = name.to_str().and_then(|n| n.strip_suffix(".po")) else { continue };
        let to = out.join(short).join("LC_MESSAGES");
        std::fs::create_dir_all(&to).expect("room for the words");
        std::fs::copy(at, to.join("wunoo-desktop.po")).expect("room for the words");
    }
    let how = slint_build::CompilerConfiguration::new()
        .with_bundled_translations(out)
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/main.slint", how).expect("compiling the interface");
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
