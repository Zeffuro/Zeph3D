use std::{env, error::Error, path::PathBuf, process::Command};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=RUSTC");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // Vulkan adapter discovery in wgpu's debug build can exceed the linker default.
        match env::var("CARGO_CFG_TARGET_ENV").as_deref() {
            Ok("msvc") => {
                println!("cargo:rustc-link-arg-bin=zeph-player=/STACK:4194304");
                link_icon()?;
            }
            Ok("gnu") => println!("cargo:rustc-link-arg-bin=zeph-player=-Wl,--stack,4194304"),
            _ => {}
        }
    }
    let rustc = Command::new(env::var_os("RUSTC").ok_or("Cargo omitted RUSTC")?)
        .arg("--version")
        .output()?;
    if !rustc.status.success() {
        return Err("rustc --version failed".into());
    }
    let rustc = String::from_utf8(rustc.stdout)?;
    println!("cargo:rustc-env=ZEPH_RUSTC={}", rustc.trim());
    println!("cargo:rustc-env=ZEPH_PROFILE={}", env::var("PROFILE")?);
    for path in ["HEAD", "packed-refs"] {
        watch_git_path(path);
    }
    if let Some(reference) = git(&["symbolic-ref", "-q", "HEAD"]) {
        watch_git_path(&reference);
    }
    if let Some(head) = git(&["rev-parse", "--verify", "HEAD"]) {
        println!("cargo:rustc-env=ZEPH_GIT_REVISION={head}");
    }
    Ok(())
}

fn link_icon() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=../zeph-editor/windows/editor.rc");
    println!("cargo:rerun-if-changed=../zeph-editor/windows/editor.ico");
    let resource = PathBuf::from(env::var_os("OUT_DIR").ok_or("Cargo omitted OUT_DIR")?)
        .join("zeph-player.res");
    let target = env::var("TARGET")?;
    let mut compiler =
        find_msvc_tools::find(&target, "rc.exe").unwrap_or_else(|| Command::new("rc.exe"));
    let status = compiler
        .current_dir("../zeph-editor/windows")
        .arg("/nologo")
        .arg("/fo")
        .arg(&resource)
        .arg("editor.rc")
        .status()?;
    if !status.success() {
        return Err(format!("Windows resource compiler exited with {status}").into());
    }
    println!(
        "cargo:rustc-link-arg-bin=zeph-player={}",
        resource.display()
    );
    Ok(())
}

fn watch_git_path(path: &str) {
    if let Some(path) = git(&["rev-parse", "--path-format=absolute", "--git-path", path])
        && std::path::Path::new(&path).exists()
    {
        println!("cargo:rerun-if-changed={path}");
    }
}

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    output.status.success().then_some(())?;
    Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
}
