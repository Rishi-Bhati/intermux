//! Support reports: a plain zip (stored entries) of logs and engine state, and its file name.

pub const MAX_ENTRY: usize = 64 * 1024 * 1024;

/// The web form for bug reports and feature requests: the page `intermux/report.py` opens on Linux.
pub const PORTAL_URL: &str = "https://reportary.onrender.com/p/nWQbq2dDTlsy89u6XBWG2UV0pz9-vQuR_WnRuU7U7bWUMVi5rqRlwDxhs8j_w6r9/";

/// `(year, month, day, hour, minute, second)` of a Unix time in UTC.
pub fn civil_from_unix(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400) as u32;
    // Days since 1970-01-01 to a proleptic Gregorian date (Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day, rem / 3600, rem % 3600 / 60, rem % 60)
}

/// `intermux-report-20261205-142530.zip`
pub fn report_file_name(civil: (i64, u32, u32, u32, u32, u32)) -> String {
    let (y, mo, d, h, mi, s) = civil;
    format!("intermux-report-{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}.zip")
}

/// An entry name that cannot climb out of the archive: forward slashes only, no drive, no `..`.
pub fn entry_name(name: &str) -> String {
    let parts: Vec<&str> = name
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != "." && *part != ".." && !part.contains(':'))
        .collect();
    if parts.is_empty() {
        "file".into()
    } else {
        parts.join("/")
    }
}

fn dos_time_date(civil: (i64, u32, u32, u32, u32, u32)) -> (u16, u16) {
    let (y, mo, d, h, mi, s) = civil;
    let year = (y.clamp(1980, 2107) - 1980) as u16;
    let date = year << 9 | (mo as u16) << 5 | d as u16;
    let time = (h as u16) << 11 | (mi as u16) << 5 | (s as u16 / 2);
    (time, date)
}

#[derive(Debug, PartialEq, Eq)]
pub enum ZipError {
    TooLarge,
    TooMany,
}

/// A zip archive of `entries` (name, bytes), stored without compression.
pub fn write_zip(
    entries: &[(String, Vec<u8>)],
    when: (i64, u32, u32, u32, u32, u32),
) -> Result<Vec<u8>, ZipError> {
    if entries.len() > u16::MAX as usize {
        return Err(ZipError::TooMany);
    }
    let (time, date) = dos_time_date(when);
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        if data.len() > MAX_ENTRY {
            return Err(ZipError::TooLarge);
        }
        let name = entry_name(name);
        let crc = crc32fast::hash(data);
        let offset = out.len() as u32;
        let size = data.len() as u32;
        // Local file header; bit 11 marks UTF-8 names.
        out.extend(0x0403_4B50u32.to_le_bytes());
        out.extend(20u16.to_le_bytes());
        out.extend(0x0800u16.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(time.to_le_bytes());
        out.extend(date.to_le_bytes());
        out.extend(crc.to_le_bytes());
        out.extend(size.to_le_bytes());
        out.extend(size.to_le_bytes());
        out.extend((name.len() as u16).to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(name.as_bytes());
        out.extend(data);
        // Central directory entry.
        central.extend(0x0201_4B50u32.to_le_bytes());
        central.extend(20u16.to_le_bytes());
        central.extend(20u16.to_le_bytes());
        central.extend(0x0800u16.to_le_bytes());
        central.extend(0u16.to_le_bytes());
        central.extend(time.to_le_bytes());
        central.extend(date.to_le_bytes());
        central.extend(crc.to_le_bytes());
        central.extend(size.to_le_bytes());
        central.extend(size.to_le_bytes());
        central.extend((name.len() as u16).to_le_bytes());
        central.extend([0u8; 8]); // extra and comment lengths, disk, internal attributes
        central.extend(0u32.to_le_bytes()); // external attributes
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
        if out.len() > u32::MAX as usize / 2 {
            return Err(ZipError::TooLarge);
        }
    }
    let central_offset = out.len() as u32;
    let central_size = central.len() as u32;
    out.extend(central);
    out.extend(0x0605_4B50u32.to_le_bytes());
    out.extend([0u8; 4]); // disk numbers
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend(central_size.to_le_bytes());
    out.extend(central_offset.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_portal_is_the_same_page_as_on_linux() {
        let linux = include_str!("../../../../intermux/report.py");
        assert!(linux.contains(&format!("REPORT_PAGE_URL = \"{PORTAL_URL}\"")));
    }

    /// Reads every entry back through the central directory, checking CRCs and sizes.
    fn read_zip(data: &[u8]) -> Vec<(String, Vec<u8>)> {
        let u16_at = |at: usize| u16::from_le_bytes(data[at..at + 2].try_into().unwrap()) as usize;
        let u32_at = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
        let end = data.len() - 22;
        assert_eq!(u32_at(end), 0x0605_4B50);
        let count = u16_at(end + 10);
        let mut at = u32_at(end + 16) as usize;
        let mut out = Vec::new();
        for _ in 0..count {
            assert_eq!(u32_at(at), 0x0201_4B50);
            let (crc, size, name_len) =
                (u32_at(at + 16), u32_at(at + 24) as usize, u16_at(at + 28));
            let local = u32_at(at + 42) as usize;
            let name = String::from_utf8(data[at + 46..at + 46 + name_len].to_vec()).unwrap();
            assert_eq!(u32_at(local), 0x0403_4B50);
            let start = local + 30 + u16_at(local + 26);
            let body = data[start..start + size].to_vec();
            assert_eq!(crc32fast::hash(&body), crc);
            out.push((name, body));
            at += 46 + name_len;
        }
        out
    }

    #[test]
    fn dates_convert_from_unix_time() {
        assert_eq!(civil_from_unix(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(civil_from_unix(951_782_400), (2000, 2, 29, 0, 0, 0));
        assert_eq!(civil_from_unix(1_796_480_730), (2026, 12, 5, 14, 25, 30));
        assert_eq!(civil_from_unix(-1), (1969, 12, 31, 23, 59, 59));
    }

    #[test]
    fn the_report_name_has_a_sortable_timestamp() {
        assert_eq!(
            report_file_name((2026, 12, 5, 14, 25, 30)),
            "intermux-report-20261205-142530.zip"
        );
        assert_eq!(
            report_file_name((2026, 1, 2, 3, 4, 5)),
            "intermux-report-20260102-030405.zip"
        );
    }

    #[test]
    fn entry_names_cannot_escape() {
        assert_eq!(entry_name(r"logs\bridge.log"), "logs/bridge.log");
        assert_eq!(entry_name(r"..\..\evil.txt"), "evil.txt");
        assert_eq!(entry_name(r"C:\Windows\x.txt"), "Windows/x.txt");
        assert_eq!(entry_name("/abs/path"), "abs/path");
        assert_eq!(entry_name(""), "file");
        assert_eq!(entry_name(".."), "file");
    }

    #[test]
    fn the_archive_reads_back_with_matching_checksums() {
        let entries = vec![
            (
                "logs/bridge.log".to_string(),
                b"line one\nline two\n".to_vec(),
            ),
            ("status.json".to_string(), br#"{"ok":true}"#.to_vec()),
            ("empty.txt".to_string(), Vec::new()),
            ("naïve.txt".to_string(), "é".as_bytes().to_vec()),
        ];
        let zip = write_zip(&entries, (2026, 12, 5, 14, 25, 30)).unwrap();
        assert_eq!(&zip[..4], b"PK\x03\x04");
        assert_eq!(read_zip(&zip), entries);
        let empty = write_zip(&[], (2026, 1, 1, 0, 0, 0)).unwrap();
        assert_eq!(empty.len(), 22);
    }
}
