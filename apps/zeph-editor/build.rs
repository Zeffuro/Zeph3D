use std::{env, error::Error, path::PathBuf, process::Command};

fn main() -> Result<(), Box<dyn Error>> {
    if env::var("CARGO_CFG_TARGET_OS")? != "windows" || env::var("CARGO_CFG_TARGET_ENV")? != "msvc"
    {
        return Ok(());
    }

    // A debug wgpu viewport can exceed the default Windows stack reserve.
    println!("cargo:rustc-link-arg-bin=zeph-editor=/STACK:4194304");
    println!("cargo:rerun-if-changed=windows/editor.rc");
    println!("cargo:rerun-if-changed=windows/editor.ico");
    let resource = PathBuf::from(env::var_os("OUT_DIR").ok_or("Cargo omitted OUT_DIR")?)
        .join("zeph-editor.res");
    let target = env::var("TARGET")?;
    let mut compiler =
        find_msvc_tools::find(&target, "rc.exe").unwrap_or_else(|| Command::new("rc.exe"));
    let status = compiler
        .current_dir("windows")
        .arg("/nologo")
        .arg("/fo")
        .arg(&resource)
        .arg("editor.rc")
        .status()?;
    if !status.success() {
        return Err(format!("Windows resource compiler exited with {status}").into());
    }
    println!(
        "cargo:rustc-link-arg-bin=zeph-editor={}",
        resource.display()
    );
    Ok(())
}
