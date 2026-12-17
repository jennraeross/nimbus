//! A small read-only ZIP reader for Office Open XML and OpenDocument files. It reads
//! the central directory, supports stored and deflate entries, rejects encrypted and
//! ZIP64 archives, and enforces a total expansion budget.

use std::io::Read;

use flate2::read::DeflateDecoder;

/// Largest single entry accepted from an archive.
const ENTRY_LIMIT: usize = 32 * 1024 * 1024;
/// Largest central directory accepted.
const CENTRAL_LIMIT: usize = 16 * 1024 * 1024;
/// Most entries accepted.
const ENTRY_COUNT_LIMIT: usize = 20_000;

/// How many decompressed bytes an archive may still hand out.
pub struct Budget {
    remaining: usize,
}

impl Budget {
    /// A budget of `bytes` decompressed bytes.
    pub fn new(bytes: usize) -> Self {
        Budget { remaining: bytes }
    }
}

struct Entry {
    name: String,
    method: u16,
    compressed_size: usize,
    uncompressed_size: usize,
    local_offset: usize,
    encrypted: bool,
}

/// A parsed ZIP archive over a byte slice.
pub struct Archive<'a> {
    bytes: &'a [u8],
    entries: Vec<Entry>,
}

impl<'a> Archive<'a> {
    /// Parses the central directory of a ZIP archive.
    pub fn open(bytes: &'a [u8]) -> Result<Self, String> {
        if bytes.len() < 22 {
            return Err("Not a ZIP archive".into());
        }
        let search_start = bytes.len().saturating_sub(22 + 65_535);
        let eocd = bytes[search_start..]
            .windows(4)
            .rposition(|window| window == b"PK\x05\x06")
            .map(|offset| search_start + offset)
            .ok_or_else(|| "Not a ZIP archive".to_string())?;
        if eocd + 22 > bytes.len() {
            return Err("Damaged ZIP archive".into());
        }
        let disk = u16_at(bytes, eocd + 4);
        let central_disk = u16_at(bytes, eocd + 6);
        if disk != 0 || central_disk != 0 {
            return Err("Multi-disk ZIP archives are not supported".into());
        }
        let count = u16_at(bytes, eocd + 10) as usize;
        let central_size = u32_at(bytes, eocd + 12) as usize;
        let central_offset = u32_at(bytes, eocd + 16) as usize;
        if count == 0xffff || central_size == 0xffff_ffff || central_offset == 0xffff_ffff {
            return Err("ZIP64 archives are not supported".into());
        }
        if count > ENTRY_COUNT_LIMIT || central_size > CENTRAL_LIMIT {
            return Err("The ZIP archive is too large".into());
        }
        let central_end = central_offset
            .checked_add(central_size)
            .ok_or_else(|| "Damaged ZIP archive".to_string())?;
        if central_end > bytes.len() {
            return Err("Damaged ZIP archive".into());
        }
        let mut entries = Vec::with_capacity(count.min(1024));
        let mut pos = central_offset;
        for _ in 0..count {
            if pos + 46 > bytes.len() || &bytes[pos..pos + 4] != b"PK\x01\x02" {
                return Err("Damaged ZIP central directory".into());
            }
            let flags = u16_at(bytes, pos + 8);
            let method = u16_at(bytes, pos + 10);
            let compressed_size = u32_at(bytes, pos + 20) as usize;
            let uncompressed_size = u32_at(bytes, pos + 24) as usize;
            let name_len = u16_at(bytes, pos + 28) as usize;
            let extra_len = u16_at(bytes, pos + 30) as usize;
            let comment_len = u16_at(bytes, pos + 32) as usize;
            let local_offset = u32_at(bytes, pos + 42) as usize;
            if compressed_size == 0xffff_ffff || uncompressed_size == 0xffff_ffff {
                return Err("ZIP64 archives are not supported".into());
            }
            let record_end = pos + 46 + name_len + extra_len + comment_len;
            if record_end > bytes.len() {
                return Err("Damaged ZIP central directory".into());
            }
            let name = String::from_utf8_lossy(&bytes[pos + 46..pos + 46 + name_len]).into_owned();
            entries.push(Entry {
                name,
                method,
                compressed_size,
                uncompressed_size,
                local_offset,
                encrypted: flags & 1 != 0,
            });
            pos = record_end;
        }
        Ok(Archive { bytes, entries })
    }

    /// Every file name in the archive.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.name.as_str())
    }

    /// Whether the archive contains a file called `name`.
    pub fn has(&self, name: &str) -> bool {
        self.entries.iter().any(|entry| entry.name == name)
    }

    /// Reads and decompresses `name`. Returns `None` when there is no such file.
    pub fn read(&self, name: &str, budget: &mut Budget) -> Result<Option<Vec<u8>>, String> {
        let Some(entry) = self.entries.iter().find(|entry| entry.name == name) else {
            return Ok(None);
        };
        if entry.encrypted {
            return Err("This Office file is password-protected".into());
        }
        let local = entry.local_offset;
        if local + 30 > self.bytes.len() || &self.bytes[local..local + 4] != b"PK\x03\x04" {
            return Err("Damaged ZIP entry header".into());
        }
        let name_len = u16_at(self.bytes, local + 26) as usize;
        let extra_len = u16_at(self.bytes, local + 28) as usize;
        let data_start = local
            .checked_add(30 + name_len + extra_len)
            .ok_or_else(|| "Damaged ZIP entry header".to_string())?;
        let data_end = data_start
            .checked_add(entry.compressed_size)
            .ok_or_else(|| "Damaged ZIP entry size".to_string())?;
        if data_end > self.bytes.len() {
            return Err("Damaged ZIP entry data".into());
        }
        let compressed = &self.bytes[data_start..data_end];
        let limit = budget.remaining.min(ENTRY_LIMIT);
        if limit == 0 {
            return Err("The Office archive expands past the preview limit".into());
        }
        let mut out = Vec::new();
        match entry.method {
            0 => {
                if compressed.len() > limit {
                    return Err("The Office archive expands past the preview limit".into());
                }
                out.extend_from_slice(compressed);
            }
            8 => {
                let mut decoder = DeflateDecoder::new(compressed).take(limit as u64 + 1);
                decoder
                    .read_to_end(&mut out)
                    .map_err(|err| format!("Cannot decompress the Office archive: {err}"))?;
                if out.len() > limit {
                    return Err("The Office archive expands past the preview limit".into());
                }
            }
            _ => return Err("Unsupported ZIP compression method in Office file".into()),
        }
        if entry.uncompressed_size != 0 && out.len() != entry.uncompressed_size {
            return Err("ZIP entry size does not match its header".into());
        }
        budget.remaining -= out.len();
        Ok(Some(out))
    }
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    use std::io::Write;

    fn zip_with(name: &str, data: &[u8], method: u16) -> Vec<u8> {
        let payload = if method == 8 {
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(data).expect("write");
            encoder.finish().expect("finish")
        } else {
            data.to_vec()
        };
        let crc = crc32(data);
        let mut out = Vec::new();
        let local_offset = 0u32;
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&payload);
        let central_offset = out.len() as u32;
        out.extend_from_slice(b"PK\x01\x02");
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&local_offset.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        let central_size = out.len() as u32 - central_offset;
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&central_size.to_le_bytes());
        out.extend_from_slice(&central_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for byte in data {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    #[test]
    fn stored_and_deflated_entries_are_read() {
        let bytes = zip_with("word/document.xml", b"<w:document>hello</w:document>", 8);
        let archive = Archive::open(&bytes).expect("archive");
        let mut budget = Budget::new(1024);
        assert!(archive.has("word/document.xml"));
        let data = archive
            .read("word/document.xml", &mut budget)
            .expect("read")
            .expect("entry");
        assert_eq!(data, b"<w:document>hello</w:document>");
        assert!(
            archive
                .read("missing", &mut budget)
                .expect("missing")
                .is_none()
        );
    }

    #[test]
    fn the_read_budget_is_enforced() {
        let bytes = zip_with("big.xml", &vec![b'a'; 2048], 8);
        let archive = Archive::open(&bytes).expect("archive");
        let mut budget = Budget::new(1024);
        assert!(archive.read("big.xml", &mut budget).is_err());
    }

    #[test]
    fn non_zip_bytes_are_rejected() {
        assert!(Archive::open(b"not a zip archive at all").is_err());
    }
}
