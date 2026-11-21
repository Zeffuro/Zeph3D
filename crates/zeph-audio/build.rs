fn main() {
    println!("cargo:rerun-if-changed=src/miniaudio.c");
    println!("cargo:rerun-if-changed=vendor/miniaudio.h");
    cc::Build::new()
        .file("src/miniaudio.c")
        .include("vendor")
        .flag_if_supported("-std=gnu11")
        .warnings(false)
        .compile("zeph_miniaudio");

    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("linux") => {
            for library in ["dl", "pthread", "m"] {
                println!("cargo:rustc-link-lib={library}");
            }
        }
        Ok("macos") => {
            for framework in ["CoreFoundation", "CoreAudio", "AudioToolbox"] {
                println!("cargo:rustc-link-lib=framework={framework}");
            }
        }
        _ => {}
    }
}
