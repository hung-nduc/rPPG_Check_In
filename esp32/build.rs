fn main() {
    // linkall.x comes from esp-hal; host builds (the library tests) need no linker script.
    if std::env::var("TARGET").is_ok_and(|t| t.starts_with("xtensa")) {
        println!("cargo:rustc-link-arg=-Tlinkall.x");
    }
}
