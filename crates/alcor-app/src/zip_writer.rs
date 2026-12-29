//! Pure-Rust zero-extra-dependency ZIP32 writer and user-path sanitizer
//! for Alcor diagnostic packs (`Alcor_FaultTrace_*.zip` / `Alcor_StutterTrace_*.zip`).

use std::io::Write;
use std::path::Path;

/// Replaces local user profile directory prefixes (e.g. `C:\Users\Alice`)
/// with `%USERPROFILE%` so exported diagnostic packs never leak usernames.
pub fn sanitize_user_paths(input: &str) -> String {
    let mut out = input.to_string();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let p = profile.trim();
        if p.len() >= 6 {
            // Match JSON double-escaped (`\\\\`), JSON single-escaped (`\\`), raw (`\`), and `/` forms.
            let esc4 = p.replace('\\', "\\\\\\\\");
            let esc2 = p.replace('\\', "\\\\");
            let fwd = p.replace('\\', "/");
            out = replace_case_insensitive(&out, &esc4, "%USERPROFILE%");
            out = replace_case_insensitive(&out, &esc2, "%USERPROFILE%");
            out = replace_case_insensitive(&out, p, "%USERPROFILE%");
            out = replace_case_insensitive(&out, &fwd, "%USERPROFILE%");
        }
    }
    if let Ok(user) = std::env::var("USERNAME") {
        let u = user.trim();
        if u.len() >= 2 {
            let pat_bs4 = format!("\\\\\\\\Users\\\\\\\\{u}\\\\\\\\");
            let pat_bs2 = format!("\\\\Users\\\\{u}\\\\");
            let pat_bs = format!("\\Users\\{u}\\");
            let pat_fs = format!("/Users/{u}/");
            out = replace_case_insensitive(&out, &pat_bs4, "\\\\\\\\Users\\\\\\\\%USERNAME%\\\\\\\\");
            out = replace_case_insensitive(&out, &pat_bs2, "\\\\Users\\\\%USERNAME%\\\\");
            out = replace_case_insensitive(&out, &pat_bs, "\\Users\\%USERNAME%\\");
            out = replace_case_insensitive(&out, &pat_fs, "/Users/%USERNAME%/");
        }
    }
    out
}

fn replace_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() || haystack.len() < needle.len() {
        return haystack.to_string();
    }
    let hay_lower = haystack.to_ascii_lowercase();
    let needle_lower = needle.to_ascii_lowercase();
    if hay_lower.len() != haystack.len() {
        // Non-ASCII byte length mismatch guard; fall back to exact match.
        return haystack.replace(needle, replacement);
    }
    let mut out = String::with_capacity(haystack.len());
    let mut pos = 0usize;
    while let Some(rel) = hay_lower[pos..].find(&needle_lower) {
        let idx = pos + rel;
        out.push_str(&haystack[pos..idx]);
        out.push_str(replacement);
        pos = idx + needle.len();
    }
    out.push_str(&haystack[pos..]);
    out
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
        }
    }
    !crc
}

struct ZipEntryMeta {
    name: String,
    crc32: u32,
    comp_size: u32,
    uncomp_size: u32,
    method: u16,
    local_offset: u32,
}

/// Minimal standards-compliant ZIP32 builder supporting STORE (0) and DEFLATE (8).
pub struct ZipBuilder {
    buf: Vec<u8>,
    entries: Vec<ZipEntryMeta>,
    compressor: Option<fn(&[u8]) -> Vec<u8>>,
}

impl ZipBuilder {
    pub fn new(compressor: Option<fn(&[u8]) -> Vec<u8>>) -> Self {
        Self {
            buf: Vec::with_capacity(64 * 1024),
            entries: Vec::new(),
            compressor,
        }
    }

    /// Adds a UTF-8 text entry after sanitizing local user profile paths.
    pub fn add_sanitized_text(&mut self, name: &str, text: &str) {
        let clean = sanitize_user_paths(text);
        self.add_bytes(name, clean.as_bytes());
    }

    /// Adds raw bytes (e.g. small Minidump `.dmp` or JSON) with optional DEFLATE compression.
    pub fn add_bytes(&mut self, name: &str, data: &[u8]) {
        let safe_name = name.replace('\\', "/");
        let name_bytes = safe_name.as_bytes();
        let crc = crc32_ieee(data);
        let uncomp_size = data.len().min(u32::MAX as usize) as u32;

        let (method, payload_owned): (u16, Option<Vec<u8>>) =
            if data.len() >= 128 && self.compressor.is_some() {
                let comp = (self.compressor.unwrap())(data);
                if comp.len() < data.len() {
                    (8, Some(comp))
                } else {
                    (0, None)
                }
            } else {
                (0, None)
            };
        let payload: &[u8] = payload_owned.as_deref().unwrap_or(data);
        let comp_size = payload.len().min(u32::MAX as usize) as u32;
        let local_offset = self.buf.len() as u32;

        // Local file header
        self.buf.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        self.buf.extend_from_slice(&20u16.to_le_bytes()); // version needed (2.0)
        self.buf.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 filename flag
        self.buf.extend_from_slice(&method.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes()); // mod time
        self.buf.extend_from_slice(&0x5821u16.to_le_bytes()); // mod date
        self.buf.extend_from_slice(&crc.to_le_bytes());
        self.buf.extend_from_slice(&comp_size.to_le_bytes());
        self.buf.extend_from_slice(&uncomp_size.to_le_bytes());
        self.buf.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes()); // extra len
        self.buf.extend_from_slice(name_bytes);
        self.buf.extend_from_slice(payload);

        self.entries.push(ZipEntryMeta {
            name: safe_name,
            crc32: crc,
            comp_size,
            uncomp_size,
            method,
            local_offset,
        });
    }

    pub fn finish(mut self) -> Vec<u8> {
        let cd_offset = self.buf.len() as u32;
        for e in &self.entries {
            let name_bytes = e.name.as_bytes();
            self.buf.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
            self.buf.extend_from_slice(&20u16.to_le_bytes()); // version made by
            self.buf.extend_from_slice(&20u16.to_le_bytes()); // version needed
            self.buf.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
            self.buf.extend_from_slice(&e.method.to_le_bytes());
            self.buf.extend_from_slice(&0u16.to_le_bytes());
            self.buf.extend_from_slice(&0x5821u16.to_le_bytes());
            self.buf.extend_from_slice(&e.crc32.to_le_bytes());
            self.buf.extend_from_slice(&e.comp_size.to_le_bytes());
            self.buf.extend_from_slice(&e.uncomp_size.to_le_bytes());
            self.buf.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // extra
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // comment
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // disk start
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // internal attr
            self.buf.extend_from_slice(&0u32.to_le_bytes()); // external attr
            self.buf.extend_from_slice(&e.local_offset.to_le_bytes());
            self.buf.extend_from_slice(name_bytes);
        }
        let cd_size = (self.buf.len() as u32).saturating_sub(cd_offset);
        let count = self.entries.len().min(u16::MAX as usize) as u16;

        // End of Central Directory record
        self.buf.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes());
        self.buf.extend_from_slice(&count.to_le_bytes());
        self.buf.extend_from_slice(&count.to_le_bytes());
        self.buf.extend_from_slice(&cd_size.to_le_bytes());
        self.buf.extend_from_slice(&cd_offset.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes());
        self.buf
    }

    pub fn write_to_file(self, path: &Path) -> std::io::Result<usize> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let bytes = self.finish();
        let pid = std::process::id();
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let mut tmp_name = path
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_else(|| std::ffi::OsString::from("export.zip"));
        tmp_name.push(format!(".{pid}.{ts}.tmp"));
        let tmp = path.with_file_name(tmp_name);
        let write_res = (|| -> std::io::Result<()> {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            Ok(())
        })();
        if let Err(err) = write_res {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
        if let Err(err) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
        Ok(bytes.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_standard_vector() {
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn zip_builder_writes_valid_headers_and_eocd() {
        let mut zb = ZipBuilder::new(None);
        zb.add_sanitized_text("hello.txt", "Alcor diagnostic pack");
        let bytes = zb.finish();
        assert_eq!(&bytes[0..4], b"PK\x03\x04");
        assert!(bytes.windows(4).any(|w| w == b"PK\x01\x02"));
        assert!(bytes.windows(4).any(|w| w == b"PK\x05\x06"));
    }

    #[test]
    fn sanitize_replaces_case_insensitive_paths() {
        let out = replace_case_insensitive(
            r"Path: c:\users\contoso\AppData\Local\foo",
            r"C:\Users\Contoso",
            "%USERPROFILE%",
        );
        assert_eq!(out, r"Path: %USERPROFILE%\AppData\Local\foo");
    }
}
