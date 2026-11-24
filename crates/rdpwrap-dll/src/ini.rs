//! Minimal INI reader for the rdpwrap schema.
//!
//! Deliberately dependency-free: this code runs inside svchost, so the fewer
//! moving parts the better. The schema is simple (sections of `key=value`,
//! `;`/`#` comments) but needs three value flavours the generic crates don't
//! give directly: hex DWORD (offsets/flags), and hex byte arrays (PatchCodes).
//!
//! Section/key lookups are case-insensitive, matching the original IniFile.cpp.

use std::collections::BTreeMap;

#[derive(Default)]
pub struct Ini {
    /// lower-cased section name -> (lower-cased key -> raw value)
    sections: BTreeMap<String, BTreeMap<String, String>>,
}

impl Ini {
    pub fn parse(text: &str) -> Ini {
        let mut ini = Ini::default();
        let mut cur = String::new();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            if let Some(rest) = line.strip_prefix('[') {
                if let Some(name) = rest.strip_suffix(']') {
                    cur = name.trim().to_lowercase();
                    ini.sections.entry(cur.clone()).or_default();
                }
                continue;
            }
            if let Some(eq) = line.find('=') {
                let key = line[..eq].trim().to_lowercase();
                // Strip an inline comment only when clearly separated; values
                // here are simple tokens, so take everything up to a ` ;`.
                let mut val = line[eq + 1..].trim().to_string();
                if let Some(c) = val.find(" ;") {
                    val.truncate(c);
                    val = val.trim().to_string();
                }
                ini.sections
                    .entry(cur.clone())
                    .or_default()
                    .insert(key, val);
            }
        }
        ini
    }

    pub fn section_exists(&self, section: &str) -> bool {
        self.sections.contains_key(&section.to_lowercase())
    }

    pub fn get_str(&self, section: &str, key: &str) -> Option<&str> {
        self.sections
            .get(&section.to_lowercase())?
            .get(&key.to_lowercase())
            .map(String::as_str)
    }

    /// INI booleans are `1`/`0` (also accept true/false/yes/no). Missing -> None.
    pub fn get_bool(&self, section: &str, key: &str) -> Option<bool> {
        match self.get_str(section, key)?.trim() {
            "1" | "true" | "True" | "yes" | "on" => Some(true),
            "0" | "false" | "False" | "no" | "off" => Some(false),
            _ => None,
        }
    }

    /// Hex DWORD, as the original INIReadDWordHex reads every numeric field
    /// (offsets and the small SLInit values alike). No `0x` prefix expected.
    pub fn get_hex(&self, section: &str, key: &str) -> Option<u32> {
        let s = self.get_str(section, key)?.trim();
        let s = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
        u32::from_str_radix(s, 16).ok()
    }

    /// Byte array written as contiguous hex pairs, e.g. `EB`, `90E9`,
    /// `B80001000089813806000090EB`. Used for [PatchCodes] entries and the
    /// optional `*Orig.x64` expected-original-bytes guards.
    pub fn get_bytes(&self, section: &str, key: &str) -> Option<Vec<u8>> {
        let s = self.get_str(section, key)?.trim();
        if s.is_empty() || s.len() % 2 != 0 {
            return None;
        }
        let mut out = Vec::with_capacity(s.len() / 2);
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let hi = (b[i] as char).to_digit(16)?;
            let lo = (b[i + 1] as char).to_digit(16)?;
            out.push((hi * 16 + lo) as u8);
            i += 2;
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
[Main]
LogFile=C:\\x\\y.txt
[PatchCodes]
jmpshort=EB
nopjmp=90E9
[10.0.26100.9818]
DefPolicyPatch.x64=1
DefPolicyOffset.x64=A9787
DefPolicyOrig.x64=7514
";

    #[test]
    fn reads_values() {
        let ini = Ini::parse(SAMPLE);
        assert!(ini.section_exists("10.0.26100.9818"));
        assert_eq!(ini.get_bool("10.0.26100.9818", "DefPolicyPatch.x64"), Some(true));
        assert_eq!(ini.get_hex("10.0.26100.9818", "DefPolicyOffset.x64"), Some(0xA9787));
        assert_eq!(ini.get_bytes("PatchCodes", "jmpshort"), Some(vec![0xEB]));
        assert_eq!(ini.get_bytes("PatchCodes", "nopjmp"), Some(vec![0x90, 0xE9]));
        assert_eq!(ini.get_bytes("10.0.26100.9818", "DefPolicyOrig.x64"), Some(vec![0x75, 0x14]));
        assert_eq!(ini.get_str("Main", "LogFile"), Some("C:\\x\\y.txt"));
    }

    #[test]
    fn case_insensitive() {
        let ini = Ini::parse(SAMPLE);
        assert_eq!(ini.get_hex("10.0.26100.9818", "defpolicyoffset.X64"), Some(0xA9787));
    }
}
