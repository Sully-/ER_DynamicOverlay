//! Resolve a layout `[style].font` value to a TTF/OTF file on disk.
//!
//! Specs are either a path (absolute, relative to the overlay DLL, or a bare
//! filename under `C:\Windows\Fonts`) or a Windows font-family name looked up
//! in the registry.

use std::path::{Path, PathBuf};

/// True when `spec` should be treated as a filesystem path rather than a family name.
pub fn is_font_path_spec(spec: &str) -> bool {
    let s = spec.trim();
    if s.is_empty() {
        return false;
    }
    if s.contains('/') || s.contains('\\') {
        return true;
    }
    let lower = s.to_ascii_lowercase();
    lower.ends_with(".ttf") || lower.ends_with(".otf") || lower.ends_with(".ttc")
}

/// True for bytes that look like a TrueType / OpenType / TTC file (ImGui asserts otherwise).
pub fn is_valid_font_data(data: &[u8]) -> bool {
    if data.len() < 4 {
        return false;
    }
    matches!(
        &data[0..4],
        [0x00, 0x01, 0x00, 0x00] // TrueType
            | b"OTTO" // CFF OpenType
            | b"true"
            | b"typ1"
            | b"ttcf" // TrueType Collection
    )
}

/// Match a user-requested family name against Windows registry font entries.
///
/// `entries` are `(display_name, filename_or_path)` pairs as stored under
/// `...\CurrentVersion\Fonts`. Display names often end with ` (TrueType)` /
/// ` (OpenType)` and collections use ` & ` between faces.
pub fn match_font_entry<'a>(
    name: &str,
    entries: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Option<&'a str> {
    let want = normalize_family(name);
    if want.is_empty() {
        return None;
    }

    let mut exact: Option<&str> = None;
    let mut prefixed: Option<&str> = None;

    for (display, file) in entries {
        if file.trim().is_empty() {
            continue;
        }
        for face in faces_from_display(display) {
            if face == want {
                exact = Some(file);
                break;
            }
            if prefixed.is_none() && (face.starts_with(&want) || want.starts_with(&face)) {
                // Prefer exact; keep first reasonable prefix as fallback (e.g. "Arial" → "Arial").
                if face.starts_with(&want) {
                    prefixed = Some(file);
                }
            }
        }
        if exact.is_some() {
            break;
        }
    }

    exact.or(prefixed)
}

fn normalize_family(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

fn faces_from_display(display: &str) -> Vec<String> {
    let mut base = display.trim().to_string();
    for suffix in [" (TrueType)", " (OpenType)", " (TrueType Collection)"] {
        if let Some(stripped) = base.strip_suffix(suffix) {
            base = stripped.to_string();
            break;
        }
        // Case-insensitive suffix strip.
        let lower = base.to_ascii_lowercase();
        let suf = suffix.to_ascii_lowercase();
        if let Some(idx) = lower.rfind(&suf) {
            if idx + suf.len() == lower.len() {
                base = base[..idx].to_string();
                break;
            }
        }
    }
    base.split(" & ")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

fn windows_fonts_dir() -> PathBuf {
    PathBuf::from(r"C:\Windows\Fonts")
}

fn resolve_path_candidate(spec: &str, base_dir: &Path) -> Option<PathBuf> {
    let path = Path::new(spec.trim());
    let candidates: Vec<PathBuf> = if path.is_absolute() {
        vec![path.to_path_buf()]
    } else {
        vec![
            base_dir.join(path),
            windows_fonts_dir().join(path.file_name().unwrap_or(path.as_os_str())),
        ]
    };
    candidates.into_iter().find(|p| p.is_file())
}

#[cfg(windows)]
fn registry_font_entries() -> Vec<(String, String)> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumValueW, RegOpenKeyExW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ,
        REG_SZ,
    };

    let mut out = Vec::new();
    let subkey = windows::core::w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Fonts");

    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        let mut hkey = Default::default();
        // SAFETY: well-known registry path; hkey out-param is initialized by the call.
        let open = unsafe { RegOpenKeyExW(root, subkey, Some(0), KEY_READ, &mut hkey) };
        if open.is_err() {
            continue;
        }

        let mut index = 0u32;
        loop {
            let mut name_buf = vec![0u16; 512];
            let mut name_len = name_buf.len() as u32;
            let mut data_buf = vec![0u16; 1024];
            let mut data_bytes = (data_buf.len() * 2) as u32;
            let mut value_type = 0u32;

            // SAFETY: name/data buffers sized above; RegEnumValueW fills them on success.
            let status = unsafe {
                RegEnumValueW(
                    hkey,
                    index,
                    Some(windows::core::PWSTR(name_buf.as_mut_ptr())),
                    &mut name_len,
                    None,
                    Some(&mut value_type),
                    Some(data_buf.as_mut_ptr().cast::<u8>()),
                    Some(&mut data_bytes),
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            index += 1;
            if value_type != REG_SZ.0 {
                continue;
            }
            let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let data_u16 = (data_bytes as usize) / 2;
            let data_len = data_u16.saturating_sub(1); // drop trailing NUL
            let file = String::from_utf16_lossy(&data_buf[..data_len.min(data_buf.len())]);
            if !name.is_empty() && !file.is_empty() {
                out.push((name, file));
            }
        }

        // SAFETY: hkey opened successfully above.
        let _ = unsafe { RegCloseKey(hkey) };
    }
    out
}

#[cfg(windows)]
fn resolve_family_name(name: &str) -> Option<PathBuf> {
    let entries = registry_font_entries();
    let borrowed: Vec<(&str, &str)> = entries
        .iter()
        .map(|(n, f)| (n.as_str(), f.as_str()))
        .collect();
    let file = match_font_entry(name, borrowed)?;
    let path = Path::new(file);
    if path.is_absolute() {
        path.is_file().then(|| path.to_path_buf())
    } else {
        let full = windows_fonts_dir().join(path);
        full.is_file().then_some(full)
    }
}

#[cfg(not(windows))]
fn resolve_family_name(_name: &str) -> Option<PathBuf> {
    None
}

/// Resolve `spec` to an existing font file, or `None` if it cannot be found.
pub fn resolve_font_path(spec: &str, base_dir: &Path) -> Option<PathBuf> {
    let spec = spec.trim();
    if spec.is_empty() {
        return None;
    }
    if is_font_path_spec(spec) {
        resolve_path_candidate(spec, base_dir)
    } else {
        resolve_family_name(spec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_spec_detection() {
        assert!(is_font_path_spec("fonts/Mantinia.ttf"));
        assert!(is_font_path_spec(r"C:\Polices\X.otf"));
        assert!(is_font_path_spec("arial.ttf"));
        assert!(is_font_path_spec("foo.TTC"));
        assert!(!is_font_path_spec("Consolas"));
        assert!(!is_font_path_spec("Segoe UI"));
        assert!(!is_font_path_spec(""));
    }

    #[test]
    fn font_data_signatures() {
        assert!(is_valid_font_data(&[0x00, 0x01, 0x00, 0x00, 0xff]));
        assert!(is_valid_font_data(b"OTTOxxxx"));
        assert!(is_valid_font_data(b"truexxxx"));
        assert!(is_valid_font_data(b"ttcfxxxx"));
        assert!(!is_valid_font_data(b"wOFF"));
        assert!(!is_valid_font_data(b"AB"));
        assert!(!is_valid_font_data(&[]));
    }

    #[test]
    fn match_prefers_exact_family() {
        let entries = [
            ("Arial Bold (TrueType)", "ariblk.ttf"),
            ("Arial (TrueType)", "arial.ttf"),
            ("Consolas (TrueType)", "consola.ttf"),
            ("Courier New & Courier New Bold (TrueType)", "cour.ttf"),
        ];
        assert_eq!(match_font_entry("Arial", entries), Some("arial.ttf"));
        assert_eq!(match_font_entry("consolas", entries), Some("consola.ttf"));
        assert_eq!(match_font_entry("Courier New", entries), Some("cour.ttf"));
        assert_eq!(match_font_entry("Missing", entries), None);
    }
}
