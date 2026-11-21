use std::{env, error::Error, process::Command};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=RUSTC");
    let rustc = Command::new(env::var_os("RUSTC").ok_or("Cargo omitted RUSTC")?)
        .arg("--version")
        .output()?;
    if !rustc.status.success() {
        return Err("rustc --version failed".into());
    }
    let rustc = String::from_utf8(rustc.stdout)?;
    println!("cargo:rustc-env=ZEPH_RUSTC={}", rustc.trim());
    println!("cargo:rustc-env=ZEPH_PROFILE={}", env::var("PROFILE")?);
    Ok(())
}
