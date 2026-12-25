fn main() {
    println!("cargo:rerun-if-changed=../../assets");
    slint_build::compile("ui/main.slint").expect("compiling the interface");
}
