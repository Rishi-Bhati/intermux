//! A reader for Windows shortcut files (`.lnk`, MS-SHLLINK) in plain Rust.
//!
//! It reads what InterMux needs to start a Start menu entry: the target path, the arguments, the
//! working folder and the name. The target comes from the link info (`LocalBasePath` plus the
//! common path suffix), or from the environment-variable block when the link has no link info.
//! Shortcuts that only carry a shell item list (packaged apps) have no target here and are skipped.

use crate::wincore::launch;

const HEADER_SIZE: u32 = 0x4C;
const LINK_CLSID: [u8; 16] = [
    0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];

const HAS_ID_LIST: u32 = 1 << 0;
const HAS_LINK_INFO: u32 = 1 << 1;
const HAS_NAME: u32 = 1 << 2;
const HAS_RELATIVE_PATH: u32 = 1 << 3;
const HAS_WORKING_DIR: u32 = 1 << 4;
const HAS_ARGUMENTS: u32 = 1 << 5;
const HAS_ICON_LOCATION: u32 = 1 << 6;
const IS_UNICODE: u32 = 1 << 7;
const FORCE_NO_LINK_INFO: u32 = 1 << 8;

const ENVIRONMENT_BLOCK: u32 = 0xA000_0001;

/// What a shortcut says. Every field is as stored; see [`Shortcut::resolve`] for the usable form.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Shortcut {
    /// Target from the link info or the environment block (may hold `%VAR%` references).
    pub target: Option<String>,
    pub name: Option<String>,
    pub relative_path: Option<String>,
    pub working_dir: Option<String>,
    pub arguments: Option<String>,
    pub icon_location: Option<String>,
}

/// A shortcut turned into something that can be started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub exe: String,
    pub arguments: String,
    pub working_dir: Option<String>,
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(count)?;
        let slice = self.data.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(offset..offset.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// ANSI text of unknown code page: ASCII stays, everything else maps to the same code point
/// (Latin-1). Unicode text is preferred wherever the file has it.
fn ansi(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

fn utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    String::from_utf16_lossy(&units)
}

fn c_string(data: &[u8], offset: usize) -> Option<&[u8]> {
    let rest = data.get(offset..)?;
    let end = rest.iter().position(|&b| b == 0)?;
    Some(&rest[..end])
}

fn c_string_utf16(data: &[u8], offset: usize) -> Option<String> {
    let rest = data.get(offset..)?;
    let end = rest
        .as_chunks::<2>()
        .0
        .iter()
        .position(|pair| *pair == [0, 0])?;
    Some(utf16(&rest[..end * 2]))
}

/// LinkInfo: the local base path plus the common path suffix.
fn link_info_target(info: &[u8]) -> Option<String> {
    let header_size = u32_at(info, 4)? as usize;
    let flags = u32_at(info, 8)?;
    if flags & 1 == 0 {
        return None; // network-only target
    }
    let base_offset = u32_at(info, 16)? as usize;
    let suffix_offset = u32_at(info, 24)? as usize;
    let (base, suffix);
    if header_size >= 0x24 {
        let base_unicode = u32_at(info, 28)? as usize;
        let suffix_unicode = u32_at(info, 32)? as usize;
        base = if base_unicode != 0 {
            c_string_utf16(info, base_unicode)?
        } else {
            ansi(c_string(info, base_offset)?)
        };
        suffix = if suffix_unicode != 0 {
            c_string_utf16(info, suffix_unicode).unwrap_or_default()
        } else {
            c_string(info, suffix_offset).map(ansi).unwrap_or_default()
        };
    } else {
        base = ansi(c_string(info, base_offset)?);
        suffix = c_string(info, suffix_offset).map(ansi).unwrap_or_default();
    }
    if base.is_empty() {
        return None;
    }
    Some(if suffix.is_empty() {
        base
    } else {
        launch::join(&base, &suffix)
    })
}

/// The text of a `StringData` entry: a character count, then that many characters.
fn string_data(reader: &mut Reader, unicode: bool) -> Option<String> {
    let count = reader.u16()? as usize;
    if unicode {
        Some(utf16(reader.take(count * 2)?))
    } else {
        Some(ansi(reader.take(count)?))
    }
}

/// Parses a shortcut file. Returns `None` for anything that is not a well-formed `.lnk`.
pub fn parse(data: &[u8]) -> Option<Shortcut> {
    let mut reader = Reader { data, at: 0 };
    if reader.u32()? != HEADER_SIZE || reader.take(16)? != LINK_CLSID {
        return None;
    }
    let flags = reader.u32()?;
    reader.take(HEADER_SIZE as usize - 24)?; // the rest of the fixed header
    let mut shortcut = Shortcut::default();

    if flags & HAS_ID_LIST != 0 {
        let size = reader.u16()? as usize;
        reader.take(size)?;
    }
    if flags & HAS_LINK_INFO != 0 {
        let start = reader.at;
        let size = reader.u32()? as usize;
        if size < 4 {
            return None;
        }
        reader.at = start;
        let info = reader.take(size)?;
        if flags & FORCE_NO_LINK_INFO == 0 {
            shortcut.target = link_info_target(info);
        }
    }
    let unicode = flags & IS_UNICODE != 0;
    if flags & HAS_NAME != 0 {
        shortcut.name = Some(string_data(&mut reader, unicode)?);
    }
    if flags & HAS_RELATIVE_PATH != 0 {
        shortcut.relative_path = Some(string_data(&mut reader, unicode)?);
    }
    if flags & HAS_WORKING_DIR != 0 {
        shortcut.working_dir = Some(string_data(&mut reader, unicode)?);
    }
    if flags & HAS_ARGUMENTS != 0 {
        shortcut.arguments = Some(string_data(&mut reader, unicode)?);
    }
    if flags & HAS_ICON_LOCATION != 0 {
        shortcut.icon_location = Some(string_data(&mut reader, unicode)?);
    }
    // Extra data blocks: size, signature, payload; a size below 4 ends the list.
    while let Some(size) = reader.u32() {
        if size < 4 {
            break;
        }
        let Some(signature) = reader.u32() else { break };
        let Some(payload) = reader.take((size as usize).saturating_sub(8)) else {
            break;
        };
        if signature == ENVIRONMENT_BLOCK && size == 0x314 && payload.len() == 0x314 - 8 {
            // TargetAnsi (260 bytes) then TargetUnicode (520 bytes).
            let unicode_part = &payload[260..];
            let end = unicode_part
                .as_chunks::<2>()
                .0
                .iter()
                .position(|pair| *pair == [0, 0])
                .unwrap_or(260);
            let target = utf16(&unicode_part[..end * 2]);
            if !target.is_empty() && shortcut.target.is_none() {
                shortcut.target = Some(target);
            }
        }
    }
    Some(shortcut)
}

impl Shortcut {
    /// The executable, arguments and working folder to start, with `%VAR%` references expanded.
    /// `lnk_dir` is the folder of the `.lnk` file, the base of a relative path.
    pub fn resolve(
        &self,
        lnk_dir: &str,
        env: impl Fn(&str) -> Option<String> + Copy,
    ) -> Option<Resolved> {
        let expand = |text: &str| launch::expand_env(text, env);
        let exe = match (&self.target, &self.relative_path) {
            (Some(target), _) => expand(target),
            (None, Some(relative)) => launch::normalize(&launch::join(lnk_dir, &expand(relative))),
            (None, None) => return None,
        };
        if !launch::is_absolute(&exe) {
            return None;
        }
        Some(Resolved {
            exe,
            arguments: self.arguments.as_deref().map(expand).unwrap_or_default(),
            working_dir: self
                .working_dir
                .as_deref()
                .map(expand)
                .filter(|dir| !dir.is_empty() && launch::is_absolute(dir)),
        })
    }
}

/// Test builders: a shortcut file assembled byte by byte.
#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    #[derive(Default)]
    pub struct Builder {
        pub id_list: Option<Vec<u8>>,
        pub local_base: Option<(String, String)>,
        pub unicode_info: bool,
        pub name: Option<String>,
        pub relative: Option<String>,
        pub working: Option<String>,
        pub arguments: Option<String>,
        pub icon: Option<String>,
        pub unicode_strings: bool,
        pub env_target: Option<String>,
    }

    fn push_string(out: &mut Vec<u8>, text: &str, unicode: bool) {
        if unicode {
            let units: Vec<u16> = text.encode_utf16().collect();
            out.extend((units.len() as u16).to_le_bytes());
            for unit in units {
                out.extend(unit.to_le_bytes());
            }
        } else {
            out.extend((text.len() as u16).to_le_bytes());
            out.extend(text.as_bytes());
        }
    }

    impl Builder {
        pub fn build(&self) -> Vec<u8> {
            let mut flags = 0u32;
            if self.id_list.is_some() {
                flags |= HAS_ID_LIST;
            }
            if self.local_base.is_some() {
                flags |= HAS_LINK_INFO;
            }
            for (present, bit) in [
                (self.name.is_some(), HAS_NAME),
                (self.relative.is_some(), HAS_RELATIVE_PATH),
                (self.working.is_some(), HAS_WORKING_DIR),
                (self.arguments.is_some(), HAS_ARGUMENTS),
                (self.icon.is_some(), HAS_ICON_LOCATION),
                (self.unicode_strings, IS_UNICODE),
            ] {
                if present {
                    flags |= bit;
                }
            }
            let mut out = Vec::new();
            out.extend(HEADER_SIZE.to_le_bytes());
            out.extend(LINK_CLSID);
            out.extend(flags.to_le_bytes());
            out.resize(HEADER_SIZE as usize, 0);
            if let Some(list) = &self.id_list {
                out.extend((list.len() as u16).to_le_bytes());
                out.extend(list);
            }
            if let Some((base, suffix)) = &self.local_base {
                let header = if self.unicode_info { 0x24u32 } else { 0x1C };
                let mut info = Vec::new();
                let mut body = Vec::new();
                let base_off = header as usize;
                body.extend(base.as_bytes());
                body.push(0);
                let suffix_off = base_off + body.len();
                body.extend(suffix.as_bytes());
                body.push(0);
                let (mut base_u, mut suffix_u) = (0usize, 0usize);
                if self.unicode_info {
                    base_u = base_off + body.len();
                    for unit in base.encode_utf16() {
                        body.extend(unit.to_le_bytes());
                    }
                    body.extend([0, 0]);
                    suffix_u = base_off + body.len();
                    for unit in suffix.encode_utf16() {
                        body.extend(unit.to_le_bytes());
                    }
                    body.extend([0, 0]);
                }
                let total = header as usize + body.len();
                info.extend((total as u32).to_le_bytes());
                info.extend(header.to_le_bytes());
                info.extend(1u32.to_le_bytes()); // VolumeIDAndLocalBasePath
                info.extend(0u32.to_le_bytes()); // VolumeIDOffset
                info.extend((base_off as u32).to_le_bytes());
                info.extend(0u32.to_le_bytes()); // CommonNetworkRelativeLinkOffset
                info.extend((suffix_off as u32).to_le_bytes());
                if self.unicode_info {
                    info.extend((base_u as u32).to_le_bytes());
                    info.extend((suffix_u as u32).to_le_bytes());
                }
                info.extend(body);
                out.extend(info);
            }
            for text in [
                &self.name,
                &self.relative,
                &self.working,
                &self.arguments,
                &self.icon,
            ]
            .into_iter()
            .flatten()
            {
                push_string(&mut out, text, self.unicode_strings);
            }
            if let Some(target) = &self.env_target {
                out.extend(0x314u32.to_le_bytes());
                out.extend(ENVIRONMENT_BLOCK.to_le_bytes());
                let mut ansi_part = target.as_bytes().to_vec();
                ansi_part.resize(260, 0);
                out.extend(ansi_part);
                let mut wide: Vec<u8> = target.encode_utf16().flat_map(u16::to_le_bytes).collect();
                wide.resize(520, 0);
                out.extend(wide);
            }
            out.extend(0u32.to_le_bytes()); // terminal block
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::Builder;
    use super::*;

    fn env(name: &str) -> Option<String> {
        match name.to_ascii_lowercase().as_str() {
            "windir" => Some(r"C:\Windows".into()),
            "programfiles" => Some(r"C:\Program Files".into()),
            _ => None,
        }
    }

    #[test]
    fn reads_target_name_arguments_and_working_folder() {
        let bytes = Builder {
            local_base: Some((r"C:\Program Files\Tool".into(), "tool.exe".into())),
            name: Some("Tool".into()),
            working: Some(r"C:\Program Files\Tool".into()),
            arguments: Some("--fast \"a b\"".into()),
            icon: Some(r"C:\Program Files\Tool\tool.exe".into()),
            unicode_strings: true,
            ..Builder::default()
        }
        .build();
        let shortcut = parse(&bytes).unwrap();
        assert_eq!(
            shortcut.target.as_deref(),
            Some(r"C:\Program Files\Tool\tool.exe")
        );
        assert_eq!(shortcut.name.as_deref(), Some("Tool"));
        assert_eq!(shortcut.arguments.as_deref(), Some("--fast \"a b\""));
        let resolved = shortcut.resolve(r"C:\ProgramData\Start", env).unwrap();
        assert_eq!(resolved.exe, r"C:\Program Files\Tool\tool.exe");
        assert_eq!(resolved.arguments, "--fast \"a b\"");
        assert_eq!(
            resolved.working_dir.as_deref(),
            Some(r"C:\Program Files\Tool")
        );
    }

    #[test]
    fn a_full_path_in_the_base_needs_no_suffix() {
        let bytes = Builder {
            local_base: Some((r"C:\Windows\notepad.exe".into(), String::new())),
            ..Builder::default()
        }
        .build();
        assert_eq!(
            parse(&bytes).unwrap().target.as_deref(),
            Some(r"C:\Windows\notepad.exe")
        );
    }

    #[test]
    fn unicode_link_info_wins_over_the_ansi_copy() {
        let bytes = Builder {
            local_base: Some((r"C:\Café".into(), "app.exe".into())),
            unicode_info: true,
            ..Builder::default()
        }
        .build();
        assert_eq!(
            parse(&bytes).unwrap().target.as_deref(),
            Some(r"C:\Café\app.exe")
        );
    }

    #[test]
    fn ansi_string_data_is_read_by_byte_count() {
        let bytes = Builder {
            local_base: Some((r"C:\App".into(), "a.exe".into())),
            name: Some("My App".into()),
            arguments: Some("-x".into()),
            ..Builder::default()
        }
        .build();
        let shortcut = parse(&bytes).unwrap();
        assert_eq!(shortcut.name.as_deref(), Some("My App"));
        assert_eq!(shortcut.arguments.as_deref(), Some("-x"));
    }

    #[test]
    fn the_shell_item_list_is_skipped() {
        let bytes = Builder {
            id_list: Some(vec![7; 33]),
            local_base: Some((r"C:\App\a.exe".into(), String::new())),
            name: Some("A".into()),
            ..Builder::default()
        }
        .build();
        let shortcut = parse(&bytes).unwrap();
        assert_eq!(shortcut.target.as_deref(), Some(r"C:\App\a.exe"));
        assert_eq!(shortcut.name.as_deref(), Some("A"));
    }

    #[test]
    fn the_environment_block_supplies_a_target_and_expands() {
        let bytes = Builder {
            env_target: Some(r"%windir%\system32\mspaint.exe".into()),
            unicode_strings: true,
            name: Some("Paint".into()),
            ..Builder::default()
        }
        .build();
        let shortcut = parse(&bytes).unwrap();
        assert_eq!(
            shortcut.target.as_deref(),
            Some(r"%windir%\system32\mspaint.exe")
        );
        assert_eq!(
            shortcut.resolve(r"C:\x", env).unwrap().exe,
            r"C:\Windows\system32\mspaint.exe"
        );
    }

    #[test]
    fn a_relative_path_is_used_when_there_is_no_target() {
        let bytes = Builder {
            relative: Some(r"..\Tool\tool.exe".into()),
            unicode_strings: true,
            ..Builder::default()
        }
        .build();
        let shortcut = parse(&bytes).unwrap();
        assert_eq!(shortcut.target, None);
        assert_eq!(
            shortcut.resolve(r"C:\Programs\Start", env).unwrap().exe,
            r"C:\Programs\Tool\tool.exe"
        );
    }

    #[test]
    fn shortcuts_without_any_target_do_not_resolve() {
        let bytes = Builder {
            name: Some("Store app".into()),
            ..Builder::default()
        }
        .build();
        assert!(parse(&bytes).unwrap().resolve(r"C:\x", env).is_none());
    }

    #[test]
    fn malformed_files_are_refused_not_panicked_on() {
        assert!(parse(b"").is_none());
        assert!(parse(b"not a shortcut at all, but long enough to hold a header........................................").is_none());
        let good = Builder {
            local_base: Some((r"C:\App\a.exe".into(), String::new())),
            name: Some("A".into()),
            ..Builder::default()
        }
        .build();
        assert!(parse(&good).is_some());
        for cut in 0..good.len() {
            let _ = parse(&good[..cut]); // must not panic at any truncation
        }
        let mut wrong_class = good.clone();
        wrong_class[4] ^= 0xFF;
        assert!(parse(&wrong_class).is_none());
        let mut huge = good.clone();
        let info_at = HEADER_SIZE as usize;
        huge[info_at..info_at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse(&huge).is_none());
    }
}
