//! Windows executable settings for `hp2_game_rust`; other targets are unaffected.
//!
//! For MSVC targets this enlarges the main-thread stack and embeds the application manifest,
//! icon and version information. The resources are written as a compiled `.res` file, which
//! both `link.exe` and `lld-link` accept as a linker input, so no resource compiler is needed.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if !(windows && msvc) {
        return;
    }
    // The game loads retail maps on the main thread. The default MSVC
    // reserve is only 1 MiB; Startup.unr overflows it during level loading.
    println!("cargo::rustc-link-arg-bin=hp2_game_rust=/STACK:16777216");
    let res = resources::write()
        .unwrap_or_else(|error| panic!("cannot build Windows resources: {error}"));
    println!("cargo::rustc-link-arg-bin=hp2_game_rust={}", res.display());
}

mod resources {
    use super::{Path, PathBuf};

    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    const RT_VERSION: u16 = 16;
    const RT_MANIFEST: u16 = 24;
    /// `CREATEPROCESS_MANIFEST_RESOURCE_ID`: the manifest the loader applies to the process.
    const MANIFEST_ID: u16 = 1;
    /// The icon group Explorer shows for the executable; `hp2-platform` also loads it for
    /// the window and taskbar icons.
    const ICON_GROUP_ID: u16 = 1;
    const VERSION_ID: u16 = 1;
    /// U.S. English, the language of every string here.
    const LANGUAGE: u16 = 0x0409;
    /// `MOVEABLE | PURE`, what resource compilers write; Windows ignores the value.
    const MEMORY_FLAGS: u16 = 0x0030;
    /// `MOVEABLE | DISCARDABLE`, what resource compilers write for icons.
    const ICON_MEMORY_FLAGS: u16 = 0x1010;

    /// Writes `hp2_game.res` into `OUT_DIR` and returns its path.
    pub(super) fn write() -> Result<PathBuf, String> {
        let manifest_dir =
            PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").map_err(|e| e.to_string())?);
        let source = manifest_dir.join("windows");
        let manifest = read(&source.join("hp2_game.manifest"))?;
        let icon = read(&source.join("hp2_game.ico"))?;
        // CMake passes the release version (CMakeLists.txt `VERSION`, which release.yml checks
        // against the tag); plain Cargo builds fall back to the workspace package version.
        println!("cargo::rerun-if-env-changed=HP2_PRODUCT_VERSION");
        let version = match std::env::var("HP2_PRODUCT_VERSION") {
            Ok(version) if !version.is_empty() => version,
            _ => std::env::var("CARGO_PKG_VERSION").map_err(|e| e.to_string())?,
        };

        let mut out = Vec::new();
        // A .res file starts with an empty resource entry that marks the 32-bit format.
        entry(&mut out, 0, 0, 0, 0, &[]);
        entry(
            &mut out,
            RT_MANIFEST,
            MANIFEST_ID,
            LANGUAGE,
            MEMORY_FLAGS,
            &manifest,
        );
        icon_group(&mut out, &icon)?;
        entry(
            &mut out,
            RT_VERSION,
            VERSION_ID,
            LANGUAGE,
            MEMORY_FLAGS,
            &version_info(&version)?,
        );

        let path = PathBuf::from(std::env::var("OUT_DIR").map_err(|e| e.to_string())?)
            .join("hp2_game.res");
        std::fs::write(&path, out).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(path)
    }

    fn read(path: &Path) -> Result<Vec<u8>, String> {
        println!("cargo::rerun-if-changed={}", path.display());
        std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn pad4(bytes: &mut Vec<u8>) {
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
    }

    /// One `RESOURCEHEADER` (type and name as ordinals) followed by DWORD-aligned data.
    fn entry(out: &mut Vec<u8>, kind: u16, name: u16, language: u16, flags: u16, data: &[u8]) {
        const HEADER_SIZE: u32 = 32;
        out.extend_from_slice(
            &u32::try_from(data.len())
                .expect("resource fits in 4 GiB")
                .to_le_bytes(),
        );
        out.extend_from_slice(&HEADER_SIZE.to_le_bytes());
        for ordinal in [kind, name] {
            out.extend_from_slice(&0xFFFF_u16.to_le_bytes());
            out.extend_from_slice(&ordinal.to_le_bytes());
        }
        out.extend_from_slice(&0_u32.to_le_bytes()); // DataVersion
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&language.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes()); // Version
        out.extend_from_slice(&0_u32.to_le_bytes()); // Characteristics
        out.extend_from_slice(data);
        pad4(out);
    }

    fn u16_at(bytes: &[u8], offset: usize) -> Result<u16, String> {
        bytes
            .get(offset..offset + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .ok_or_else(|| "truncated .ico".to_owned())
    }

    fn u32_at(bytes: &[u8], offset: usize) -> Result<u32, String> {
        bytes
            .get(offset..offset + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or_else(|| "truncated .ico".to_owned())
    }

    /// Splits an .ico file into one `RT_ICON` per image plus the `RT_GROUP_ICON` directory,
    /// which is the .ico directory with each file offset replaced by the image's resource ID.
    fn icon_group(out: &mut Vec<u8>, ico: &[u8]) -> Result<(), String> {
        if u16_at(ico, 0)? != 0 || u16_at(ico, 2)? != 1 {
            return Err("hp2_game.ico is not an icon file".into());
        }
        let count = u16_at(ico, 4)?;
        if count == 0 {
            return Err("hp2_game.ico has no images".into());
        }
        let mut group = Vec::new();
        group.extend_from_slice(&ico[..6]);
        for index in 0..count {
            let at = 6 + usize::from(index) * 16;
            let directory = ico.get(at..at + 16).ok_or("truncated .ico directory")?;
            let size = usize::try_from(u32_at(ico, at + 8)?).map_err(|e| e.to_string())?;
            let offset = usize::try_from(u32_at(ico, at + 12)?).map_err(|e| e.to_string())?;
            let image = ico
                .get(offset..offset + size)
                .ok_or("icon image outside the .ico file")?;
            let id = index + 1;
            entry(out, RT_ICON, id, LANGUAGE, ICON_MEMORY_FLAGS, image);
            // GRPICONDIRENTRY: the first 12 bytes of ICONDIRENTRY, then a 16-bit resource ID.
            group.extend_from_slice(&directory[..12]);
            group.extend_from_slice(&id.to_le_bytes());
        }
        entry(
            out,
            RT_GROUP_ICON,
            ICON_GROUP_ID,
            LANGUAGE,
            ICON_MEMORY_FLAGS,
            &group,
        );
        Ok(())
    }

    /// Splits `major.minor.patch[-pre][+build]` into the four 16-bit VERSIONINFO fields.
    pub(super) fn version_numbers(version: &str) -> Result<[u16; 4], String> {
        let core = version.split(['-', '+']).next().unwrap_or_default();
        let mut numbers = [0_u16; 4];
        let mut parts = core.split('.');
        for (slot, part) in numbers.iter_mut().zip(parts.by_ref()) {
            *slot = part
                .parse()
                .map_err(|_| format!("version {version:?} is not numeric"))?;
        }
        if parts.next().is_some() {
            return Err(format!("version {version:?} has more than four parts"));
        }
        Ok(numbers)
    }

    fn utf16z(text: &str) -> Vec<u8> {
        text.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    /// One VERSIONINFO block: header, key, value and DWORD-aligned children.
    /// `text` selects wType 1 (value length in UTF-16 units) over binary data.
    fn block(key: &str, value: &[u8], text: bool, children: &[Vec<u8>]) -> Vec<u8> {
        let mut bytes = vec![0; 6];
        bytes.extend(utf16z(key));
        pad4(&mut bytes);
        bytes.extend_from_slice(value);
        for child in children {
            pad4(&mut bytes);
            bytes.extend_from_slice(child);
        }
        let length = u16::try_from(bytes.len()).expect("version block fits in 64 KiB");
        let value_length = if text { value.len() / 2 } else { value.len() };
        let value_length = u16::try_from(value_length).expect("version value fits in 64 KiB");
        bytes[0..2].copy_from_slice(&length.to_le_bytes());
        bytes[2..4].copy_from_slice(&value_length.to_le_bytes());
        bytes[4..6].copy_from_slice(&u16::from(text).to_le_bytes());
        bytes
    }

    pub(super) fn version_info(version: &str) -> Result<Vec<u8>, String> {
        let [major, minor, patch, build] = version_numbers(version)?;
        let most = (u32::from(major) << 16) | u32::from(minor);
        let least = (u32::from(patch) << 16) | u32::from(build);
        let mut fixed = Vec::with_capacity(52);
        for value in [
            0xFEEF_04BD_u32, // signature
            0x0001_0000,     // structure version 1.0
            most,            // file version
            least,
            most, // product version
            least,
            0x3F,        // VS_FFI_FILEFLAGSMASK
            0,           // no flags: release build
            0x0004_0004, // VOS_NT_WINDOWS32
            1,           // VFT_APP
            0,
            0, // no file date
            0,
        ] {
            fixed.extend_from_slice(&value.to_le_bytes());
        }
        let string = |key: &str, value: &str| block(key, &utf16z(value), true, &[]);
        let strings = [
            string("FileDescription", "Harry Potter and the Chamber of Secrets"),
            string("FileVersion", version),
            string("InternalName", "hp2_game_rust"),
            string(
                "LegalCopyright",
                "Copyright (c) 2026 the hp2 authors. MIT License; game data not included.",
            ),
            string("OriginalFilename", "hp2_game_rust.exe"),
            string("ProductName", "Harry Potter and the Chamber of Secrets"),
            string("ProductVersion", version),
        ];
        // Language 0x0409 with code page 1200 (UTF-16), matching the string table key.
        let table = block("040904B0", &[], true, &strings);
        let string_info = block("StringFileInfo", &[], true, &[table]);
        let translation = block("Translation", &[0x09, 0x04, 0xB0, 0x04], false, &[]);
        let var_info = block("VarFileInfo", &[], true, &[translation]);
        Ok(block(
            "VS_VERSION_INFO",
            &fixed,
            false,
            &[string_info, var_info],
        ))
    }
}
