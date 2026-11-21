use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Machine {
    os: String,
    arch: String,
    logical_threads_available: Option<usize>,
    os_build_or_kernel: Option<String>,
    cpu_model: Option<String>,
    ram_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) power_mode: Option<String>,
}

impl Machine {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            !self.os.trim().is_empty()
                && !self.arch.trim().is_empty()
                && self.logical_threads_available != Some(0)
                && self.ram_bytes != Some(0)
                && self
                    .os_build_or_kernel
                    .as_deref()
                    .is_none_or(|value| !value.trim().is_empty())
                && self
                    .cpu_model
                    .as_deref()
                    .is_none_or(|value| !value.trim().is_empty())
                && self
                    .power_mode
                    .as_deref()
                    .is_none_or(|value| !value.trim().is_empty()),
            "invalid benchmark machine metadata"
        );
        Ok(())
    }
}

#[derive(Default)]
#[cfg_attr(target_os = "windows", derive(serde::Deserialize))]
struct NativeMachine {
    os_build_or_kernel: Option<String>,
    cpu_model: Option<String>,
    ram_bytes: Option<u64>,
    power_mode: Option<String>,
}

pub(crate) fn collect() -> Machine {
    let native = native_machine();
    Machine {
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        logical_threads_available: std::thread::available_parallelism()
            .ok()
            .map(|count| count.get()),
        os_build_or_kernel: native.os_build_or_kernel,
        cpu_model: native.cpu_model,
        ram_bytes: native.ram_bytes,
        power_mode: native.power_mode,
    }
}

#[cfg(target_os = "windows")]
fn native_machine() -> NativeMachine {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::path::PathBuf;

    const SCRIPT: &str = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$ErrorActionPreference = 'SilentlyContinue'
$cpu = (Get-ItemProperty 'HKLM:\HARDWARE\DESCRIPTION\System\CentralProcessor\0').ProcessorNameString
$nt = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
Add-Type -AssemblyName Microsoft.VisualBasic
$ram = ([Microsoft.VisualBasic.Devices.ComputerInfo]::new()).TotalPhysicalMemory
$build = if ($nt.CurrentBuild) { "$($nt.CurrentBuild).$($nt.UBR)" }
$model = if ($cpu) { $cpu.Trim() }
$scheme = & "$env:SystemRoot\System32\powercfg.exe" /GetActiveScheme
$guid = [regex]::Match(($scheme -join ' '), '\b[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}\b').Value
[pscustomobject]@{
    os_build_or_kernel = $build
    cpu_model = $model
    ram_bytes = $ram
    power_mode = if ($guid) { $guid.ToLowerInvariant() }
} | ConvertTo-Json -Compress
"#;
    let Some(system_root) = std::env::var_os("SystemRoot") else {
        return NativeMachine::default();
    };
    let system_powershell =
        PathBuf::from(system_root).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let encoded = STANDARD.encode(
        SCRIPT
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    command_output(
        system_powershell,
        &[
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
            &encoded,
        ],
    )
    .and_then(|json| serde_json::from_str(json.trim_start_matches('\u{feff}')).ok())
    .unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn native_machine() -> NativeMachine {
    use std::fs;

    let cpu_model = fs::read_to_string("/proc/cpuinfo").ok().and_then(|cpu| {
        cpu.lines()
            .filter_map(|line| line.split_once(':'))
            .find_map(|(name, value)| {
                matches!(name.trim(), "model name" | "Hardware").then(|| value.trim().to_owned())
            })
    });
    let ram_bytes = fs::read_to_string("/proc/meminfo").ok().and_then(|mem| {
        mem.lines()
            .find_map(|line| line.strip_prefix("MemTotal:"))?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()?
            .checked_mul(1024)
    });
    let os_build_or_kernel = fs::read_to_string("/proc/sys/kernel/osrelease")
        .ok()
        .map(|release| release.trim().to_owned());
    NativeMachine {
        os_build_or_kernel,
        cpu_model,
        ram_bytes,
        power_mode: linux_power_mode(std::path::Path::new("/sys/devices/system/cpu/cpufreq")),
    }
}

#[cfg(target_os = "linux")]
fn linux_power_mode(directory: &std::path::Path) -> Option<String> {
    let mut governors = Vec::new();
    for entry in std::fs::read_dir(directory).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let Some(policy) = name
            .to_str()
            .and_then(|name| name.strip_prefix("policy"))
            .and_then(|number| number.parse::<u32>().ok())
        else {
            continue;
        };
        let value = std::fs::read_to_string(entry.path().join("scaling_governor")).ok()?;
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        governors.push((policy, value.to_owned()));
    }

    let uniform = &governors.first()?.1;
    if governors.iter().all(|(_, governor)| governor == uniform) {
        return Some(uniform.clone());
    }
    governors.sort_unstable_by_key(|(policy, _)| *policy);
    Some(
        governors
            .into_iter()
            .map(|(policy, mode)| format!("policy{policy}={mode}"))
            .collect::<Vec<_>>()
            .join(","),
    )
}

#[cfg(target_os = "macos")]
fn native_machine() -> NativeMachine {
    NativeMachine {
        cpu_model: command_output("/usr/sbin/sysctl", &["-n", "machdep.cpu.brand_string"]),
        ram_bytes: command_output("/usr/sbin/sysctl", &["-n", "hw.memsize"])
            .and_then(|text| text.parse().ok()),
        os_build_or_kernel: command_output("/usr/bin/sw_vers", &["-buildVersion"]),
        power_mode: None,
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
fn native_machine() -> NativeMachine {
    NativeMachine::default()
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn command_output(program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim();
    (output.status.success() && !text.is_empty()).then(|| text.to_owned())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn power_mode_tracks_uniform_mixed_and_unreadable_governors() -> Result<()> {
        let root = tempfile::tempdir()?;
        let setup = |policy, governor| -> Result<_> {
            let directory = root.path().join(policy);
            fs::create_dir(&directory)?;
            let path = directory.join("scaling_governor");
            fs::write(&path, governor)?;
            Ok(path)
        };
        assert_eq!(linux_power_mode(root.path()), None);
        setup("policy10", "performance\n")?;
        let first = setup("policy2", "performance\n")?;
        assert_eq!(
            linux_power_mode(root.path()).as_deref(),
            Some("performance")
        );
        fs::write(&first, "powersave\n")?;
        assert_eq!(
            linux_power_mode(root.path()).as_deref(),
            Some("policy2=powersave,policy10=performance")
        );
        fs::remove_file(first)?;
        assert_eq!(linux_power_mode(root.path()), None);
        Ok(())
    }
}
