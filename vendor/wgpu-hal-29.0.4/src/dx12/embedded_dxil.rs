use std::sync::OnceLock;

use windows::{
    core::{Interface, PCWSTR},
    Win32::{
        Foundation::HMODULE,
        Graphics::Direct3D::Dxc::IDxcCompiler3,
        System::{
            Diagnostics::Debug::ReadProcessMemory,
            LibraryLoader::{
                GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            },
            Threading::GetCurrentProcess,
        },
    },
};

struct CompilerBuild {
    pe_rva: usize,
    pe: &'static [u8; 24],
    codeview_rva: usize,
    codeview: &'static [u8; 24],
}

const BUILDS: [CompilerBuild; 2] = [
    CompilerBuild {
        pe_rva: 272,
        pe: b"PE\0\0d\x86\x06\0\x14\x18jj\0\0\0\0\0\0\0\0\xf0\0\x22\x20",
        codeview_rva: 24563068,
        codeview: b"RSDS\xe6\xaeW\x01\x11\xe3\xc4O\x9f\xca\xd3\x8d}'\xe6%\x01\0\0\0",
    },
    CompilerBuild {
        pe_rva: 120,
        pe: b"PE\0\0d\x86\x09\0\x83=\xbcj\0\0\0\0\0\0\0\0\xf0\0\x22\x20",
        codeview_rva: 22882376,
        codeview: b"RSDS>\x06a-'\x1fJ\xbcLLD PDB.\x01\0\0\0",
    },
];

struct Stage {
    profile: &'static str,
    hlsl: &'static str,
    dxil: [&'static [u8]; BUILDS.len()],
}

macro_rules! stage {
    ($entry:literal, $profile:literal) => {
        Stage {
            profile: $profile,
            hlsl: include_str!(concat!("indexed_material_dxil/", $entry, ".hlsl")),
            dxil: [
                include_bytes!(concat!("indexed_material_dxil/", $entry, ".july-2026.dxil")),
                include_bytes!(concat!(
                    "indexed_material_dxil/",
                    $entry,
                    ".july-2026-alternate.dxil"
                )),
            ],
        }
    };
}

/// Arguments must be live, null-terminated wide strings from the DXC call.
pub(super) unsafe fn lookup(
    (entry, profile): (&str, &str),
    source: &str,
    args: &[PCWSTR],
    compiler: &IDxcCompiler3,
    build: &OnceLock<Option<usize>>,
) -> Option<&'static [u8]> {
    let stage = match entry {
        "fs_indexed_material" => stage!("fs_indexed_material", "ps_6_8"),
        "vs_indexed_material_basis" => stage!("vs_indexed_material_basis", "vs_6_8"),
        "vs_indexed_material_direct" => stage!("vs_indexed_material_direct", "vs_6_8"),
        _ => return None,
    };
    let expected = [
        "Indexed visibility surface shader",
        "-E",
        entry,
        "-T",
        profile,
        "-HV",
        "2018",
        "-no-warnings",
        "-Ges",
    ];
    let result = if profile != stage.profile {
        Err("profile")
    } else if args.len() != expected.len()
        || !args.iter().zip(expected).all(|(arg, want)| {
            unsafe { arg.as_wide() }
                .iter()
                .copied()
                .eq(want.encode_utf16())
        })
    {
        Err("arguments")
    } else if source != stage.hlsl {
        Err("source")
    } else {
        build
            .get_or_init(|| compiler_build(compiler))
            .map(|index| stage.dxil[index])
            .ok_or("compiler")
    };
    if std::env::var_os("ZEPH_DXIL_TRACE").as_deref() == Some(std::ffi::OsStr::new("1")) {
        let (mode, reason) = match result {
            Ok(_) => ("hit", "embedded"),
            Err(reason) => ("miss", reason),
        };
        std::eprintln!("ZEPH_EMBEDDED_DXIL\t{mode}\t{entry}\t{profile}\t{reason}");
    }
    result.ok()
}

fn compiler_build(compiler: &IDxcCompiler3) -> Option<usize> {
    let mut module = HMODULE::default();
    let address = PCWSTR(compiler.vtable().Compile as *const () as *const u16);
    // The dynamic compiler retains the library for the lifetime of this interface.
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address,
            &mut module,
        )
    }
    .ok()?;
    BUILDS.iter().position(|build| {
        image_bytes(module, build.pe_rva).as_ref() == Some(build.pe)
            && image_bytes(module, build.codeview_rva).as_ref() == Some(build.codeview)
    })
}

fn image_bytes(module: HMODULE, rva: usize) -> Option<[u8; 24]> {
    let address = (module.0 as usize).checked_add(rva)?;
    let mut bytes = [0; 24];
    let mut count = 0;
    unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            address as *const _,
            bytes.as_mut_ptr().cast(),
            bytes.len(),
            Some(&mut count),
        )
    }
    .ok()?;
    (count == bytes.len()).then_some(bytes)
}
