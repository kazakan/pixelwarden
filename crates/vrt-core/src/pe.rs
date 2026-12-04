//! Minimal PE (Windows executable) reader: lists imported DLLs so the
//! Windows adapter can tell whether a target links SDL2/SDL3 dynamically
//! (proxy-DLL advanced mode possible) or statically (black-box only).
//! Platform independent, so it is tested on any host.

use serde::Serialize;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum PeError {
    #[error("not a PE file: {0}")]
    NotPe(&'static str),
    #[error("truncated or corrupt PE: {0}")]
    Corrupt(&'static str),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PeInfo {
    /// `x86`, `x64`, `arm64` or `0x....`.
    pub machine: String,
    pub is_64: bool,
    /// Imported DLL names (normal + delay-load), as written in the file.
    pub imports: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SdlVersion {
    Sdl2,
    Sdl3,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "link", rename_all = "snake_case")]
pub enum SdlLink {
    /// Imports SDL2.dll / SDL3.dll: a proxy DLL can be dropped next to a copy of the exe.
    Dynamic { version: SdlVersion },
    /// SDL symbols found inside the exe (heuristic): black-box mode only.
    Static { version: SdlVersion },
    None,
}

impl std::fmt::Display for SdlLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let v = |v: &SdlVersion| match v {
            SdlVersion::Sdl2 => "SDL2",
            SdlVersion::Sdl3 => "SDL3",
            SdlVersion::Unknown => "SDL (version unknown)",
        };
        match self {
            SdlLink::Dynamic { version } => write!(f, "{} (dynamic)", v(version)),
            SdlLink::Static { version } => write!(f, "{} (static, heuristic)", v(version)),
            SdlLink::None => write!(f, "no SDL"),
        }
    }
}

fn u16_at(b: &[u8], o: usize) -> Result<u16, PeError> {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or(PeError::Corrupt("u16 out of range"))
}
fn u32_at(b: &[u8], o: usize) -> Result<u32, PeError> {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or(PeError::Corrupt("u32 out of range"))
}

struct Section {
    va: u32,
    vsize: u32,
    raw_ptr: u32,
    raw_size: u32,
}

fn rva_to_off(sections: &[Section], rva: u32) -> Option<usize> {
    sections.iter().find_map(|s| {
        let size = s.vsize.max(s.raw_size);
        (rva >= s.va && rva < s.va + size).then(|| (rva - s.va + s.raw_ptr) as usize)
    })
}

fn cstr_at(b: &[u8], off: usize) -> Option<String> {
    let rest = b.get(off..)?;
    let end = rest.iter().position(|&c| c == 0)?.min(260);
    Some(String::from_utf8_lossy(&rest[..end]).into_owned())
}

pub fn parse(b: &[u8]) -> Result<PeInfo, PeError> {
    if b.get(0..2) != Some(b"MZ") {
        return Err(PeError::NotPe("missing MZ"));
    }
    let pe = u32_at(b, 0x3c)? as usize;
    if b.get(pe..pe + 4) != Some(b"PE\0\0") {
        return Err(PeError::NotPe("missing PE signature"));
    }
    let coff = pe + 4;
    let machine_raw = u16_at(b, coff)?;
    let nsec = u16_at(b, coff + 2)? as usize;
    let opt_size = u16_at(b, coff + 16)? as usize;
    let opt = coff + 20;
    let magic = u16_at(b, opt)?;
    let is_64 = match magic {
        0x10b => false,
        0x20b => true,
        _ => return Err(PeError::Corrupt("unknown optional header magic")),
    };
    let dirs = opt + if is_64 { 112 } else { 96 };
    let ndirs = u32_at(b, dirs - 4)? as usize;
    let dir = |i: usize| -> Result<(u32, u32), PeError> {
        if i >= ndirs {
            return Ok((0, 0));
        }
        Ok((u32_at(b, dirs + i * 8)?, u32_at(b, dirs + i * 8 + 4)?))
    };
    let sec_tab = opt + opt_size;
    let mut sections = Vec::with_capacity(nsec);
    for i in 0..nsec {
        let s = sec_tab + i * 40;
        sections.push(Section { vsize: u32_at(b, s + 8)?, va: u32_at(b, s + 12)?, raw_size: u32_at(b, s + 16)?, raw_ptr: u32_at(b, s + 20)? });
    }
    let mut imports = Vec::new();
    // Normal imports: IMAGE_IMPORT_DESCRIPTOR (20 bytes), Name RVA at +12.
    let (imp_rva, _) = dir(1)?;
    if imp_rva != 0 {
        let mut off = rva_to_off(&sections, imp_rva).ok_or(PeError::Corrupt("import table outside sections"))?;
        for _ in 0..4096 {
            let name_rva = u32_at(b, off + 12)?;
            let first_thunk = u32_at(b, off + 16)?;
            if name_rva == 0 && first_thunk == 0 {
                break;
            }
            if let Some(n) = rva_to_off(&sections, name_rva).and_then(|o| cstr_at(b, o)) {
                imports.push(n);
            }
            off += 20;
        }
    }
    // Delay-load imports: IMAGE_DELAYLOAD_DESCRIPTOR (32 bytes), DllNameRVA at +4.
    let (dl_rva, _) = dir(13)?;
    if dl_rva != 0 {
        if let Some(mut off) = rva_to_off(&sections, dl_rva) {
            for _ in 0..4096 {
                let name_rva = u32_at(b, off + 4)?;
                if name_rva == 0 {
                    break;
                }
                if let Some(n) = rva_to_off(&sections, name_rva).and_then(|o| cstr_at(b, o)) {
                    imports.push(n);
                }
                off += 32;
            }
        }
    }
    let machine = match machine_raw {
        0x14c => "x86".to_string(),
        0x8664 => "x64".to_string(),
        0xaa64 => "arm64".to_string(),
        m => format!("0x{m:04x}"),
    };
    Ok(PeInfo { machine, is_64, imports })
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Classify how a binary uses SDL.
pub fn detect_sdl(bytes: &[u8], info: &PeInfo) -> SdlLink {
    for i in &info.imports {
        let l = i.to_ascii_lowercase();
        if l == "sdl2.dll" {
            return SdlLink::Dynamic { version: SdlVersion::Sdl2 };
        }
        if l == "sdl3.dll" {
            return SdlLink::Dynamic { version: SdlVersion::Sdl3 };
        }
    }
    // Static linking leaves SDL's own strings (hint names, error messages) in the binary.
    // The marker strings are assembled at run time so that this program's own
    // binary (vrt.exe) does not contain them and look like a static SDL build.
    let m = |suffix: &str| [&b"SDL"[..], suffix.as_bytes()].concat();
    let has = |suffix: &str| contains(bytes, &m(suffix));
    let generic = ["_VIDEODRIVER", "_RENDER_DRIVER", "_CreateWindow"].iter().filter(|s| has(s)).count();
    let sdl3 = has(".window.create.");
    let sdl2 = has("_GAMECONTROLLERCONFIG");
    if generic >= 2 || sdl3 || (generic >= 1 && sdl2) {
        let v = match (sdl3, sdl2) {
            (true, _) => SdlVersion::Sdl3,
            (false, true) => SdlVersion::Sdl2,
            _ => SdlVersion::Unknown,
        };
        return SdlLink::Static { version: v };
    }
    SdlLink::None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Build a tiny PE32+ image with one `.idata` section importing `dlls`.
    pub fn fake_pe(dlls: &[&str], extra: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; 0x400];
        b[0..2].copy_from_slice(b"MZ");
        b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        b[0x80..0x84].copy_from_slice(b"PE\0\0");
        let coff = 0x84;
        b[coff..coff + 2].copy_from_slice(&0x8664u16.to_le_bytes());
        b[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes());
        let opt_size: u16 = 112 + 16 * 8;
        b[coff + 16..coff + 18].copy_from_slice(&opt_size.to_le_bytes());
        let opt = coff + 20;
        b[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        let dirs = opt + 112;
        b[dirs - 4..dirs].copy_from_slice(&16u32.to_le_bytes());
        // Import dir -> RVA 0x1000
        b[dirs + 8..dirs + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        let sec = opt + opt_size as usize;
        b[sec..sec + 6].copy_from_slice(b".idata");
        let raw_ptr = 0x200u32;
        b[sec + 8..sec + 12].copy_from_slice(&0x200u32.to_le_bytes()); // vsize
        b[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes()); // va
        b[sec + 16..sec + 20].copy_from_slice(&0x200u32.to_le_bytes()); // raw size
        b[sec + 20..sec + 24].copy_from_slice(&raw_ptr.to_le_bytes());
        // Descriptors at raw 0x200, names after them.
        let mut name_off = 0x200 + 20 * (dlls.len() + 1);
        for (i, d) in dlls.iter().enumerate() {
            let desc = 0x200 + i * 20;
            let name_rva = 0x1000 + (name_off - 0x200) as u32;
            b[desc + 12..desc + 16].copy_from_slice(&name_rva.to_le_bytes());
            b[desc + 16..desc + 20].copy_from_slice(&0x1100u32.to_le_bytes());
            b[name_off..name_off + d.len()].copy_from_slice(d.as_bytes());
            name_off += d.len() + 1;
        }
        b.extend_from_slice(extra);
        b
    }

    #[test]
    fn parses_imports_and_detects_dynamic_sdl() {
        let pe = fake_pe(&["KERNEL32.dll", "SDL2.dll"], &[]);
        let info = parse(&pe).unwrap();
        assert_eq!(info.machine, "x64");
        assert!(info.is_64);
        assert_eq!(info.imports, vec!["KERNEL32.dll", "SDL2.dll"]);
        assert_eq!(detect_sdl(&pe, &info), SdlLink::Dynamic { version: SdlVersion::Sdl2 });
        let pe = fake_pe(&["SDL3.dll"], &[]);
        assert_eq!(detect_sdl(&pe, &parse(&pe).unwrap()), SdlLink::Dynamic { version: SdlVersion::Sdl3 });
    }

    #[test]
    fn detects_static_sdl_heuristically() {
        let pe = fake_pe(&["KERNEL32.dll"], b"..SDL_VIDEODRIVER..SDL.window.create.flags..");
        assert_eq!(detect_sdl(&pe, &parse(&pe).unwrap()), SdlLink::Static { version: SdlVersion::Sdl3 });
        let pe = fake_pe(&["KERNEL32.dll"], &[]);
        assert_eq!(detect_sdl(&pe, &parse(&pe).unwrap()), SdlLink::None);
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(parse(b"hello"), Err(PeError::NotPe("missing MZ")));
        let mut b = vec![0u8; 0x100];
        b[0..2].copy_from_slice(b"MZ");
        assert!(parse(&b).is_err());
    }
}
