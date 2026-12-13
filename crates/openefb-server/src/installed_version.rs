//! The version of the installed efbX application.
//!
//! The original connector reports the version of its own executable in
//! `/efbx/version`, so the frontend can tell the pilot that the installed
//! shell is outdated. The port serves the frontend of the installed
//! efbX application and therefore reports the version of that executable.

use std::path::Path;

/// Reads the file version of an executable.
///
/// The original uses `FileVersionInfo.GetVersionInfo`, which reads the
/// version resource of the executable. The port reads the same resource
/// with the Windows API and parses the version document of the resource.
#[cfg(windows)]
pub(crate) fn file_version(path: &Path) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW};

    let wide = path
        .as_os_str()
        .to_str()?
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<u16>>();
    let wide = PCWSTR(wide.as_ptr());

    let mut handle = 0_u32;
    let size = unsafe { GetFileVersionInfoSizeW(wide, Some(&mut handle)) };
    if size == 0 {
        return None;
    }

    let mut buffer = vec![0_u8; size as usize];
    unsafe {
        GetFileVersionInfoW(
            wide,
            Some(handle),
            size,
            buffer.as_mut_ptr().cast::<core::ffi::c_void>(),
        )
    }
    .ok()?;

    parse_version_document(&buffer)
}

/// Reads the file version of an executable.
#[cfg(not(windows))]
pub(crate) fn file_version(_path: &Path) -> Option<String> {
    None
}

/// The version of the installed efbX application.
///
/// The original connector is the executable of the installed application,
/// so the port looks for it next to the frontend.
pub fn installed_efbx_version(frontend_root: Option<&Path>) -> Option<String> {
    let root = frontend_root?;
    let directory = root.parent()?;
    let executable = directory.join("efbX.exe");
    file_version(&executable)
}

/// The header of a block of the version document.
///
/// The version document is a tree of blocks. Every block starts with its
/// length, the length of its value, its kind and its name.
#[derive(Debug, Clone)]
struct BlockHeader {
    /// The length of the whole block in bytes.
    length: usize,
    /// The length of the value of the block.
    value_length: usize,
    /// The kind of the block. `1` marks a text value.
    kind: u16,
    /// The name of the block.
    key: String,
    /// The offset of the value of the block inside the block.
    value_offset: usize,
}

impl BlockHeader {
    /// Reads the header of the block at the start of the document.
    fn read(document: &[u8]) -> Option<Self> {
        if document.len() < 6 {
            return None;
        }
        let length = u16::from_le_bytes([document[0], document[1]]) as usize;
        if length < 6 || length > document.len() {
            return None;
        }
        let value_length = u16::from_le_bytes([document[2], document[3]]) as usize;
        let kind = u16::from_le_bytes([document[4], document[5]]);

        let mut offset = 6;
        let mut name = Vec::new();
        loop {
            if offset + 2 > length {
                return None;
            }
            let character = u16::from_le_bytes([document[offset], document[offset + 1]]);
            offset += 2;
            if character == 0 {
                break;
            }
            name.push(character);
        }
        // The value starts at the next four byte boundary.
        let value_offset = align4(offset);

        Some(Self {
            length,
            value_length,
            kind,
            key: String::from_utf16_lossy(&name),
            value_offset,
        })
    }

    /// The length of the value of the block in bytes.
    ///
    /// The value of a text block is measured in characters, every other
    /// value is measured in bytes.
    fn value_bytes(&self) -> usize {
        if self.value_length == 0 {
            0
        } else if self.kind == 1 {
            self.value_length * 2
        } else {
            self.value_length
        }
    }
}

/// Rounds an offset up to the next four byte boundary.
///
/// The version resource aligns every value and every child structure to a
/// DWORD boundary.
fn align4(offset: usize) -> usize {
    (offset + 3) & !3
}

/// One block of the version document.
#[derive(Debug, Clone)]
struct Block<'a> {
    header: BlockHeader,
    bytes: &'a [u8],
}

impl<'a> Block<'a> {
    /// The value of the block.
    fn value(&self) -> &'a [u8] {
        self.bytes
            .get(self.header.value_offset..)
            .unwrap_or_default()
    }

    /// The children of the block.
    fn children(&self) -> &'a [u8] {
        let start = align4(self.header.value_offset + self.header.value_bytes());
        self.bytes
            .get(start..self.header.length)
            .unwrap_or_default()
    }
}

/// Finds the first block of a list of blocks.
///
/// The length of a block does not count the padding that aligns the next
/// block to a DWORD boundary, so the rest of the list starts at the next
/// four byte boundary.
fn next_block(children: &[u8]) -> Option<(Block<'_>, &[u8])> {
    let header = BlockHeader::read(children)?;
    let bytes = children.get(..header.length)?;
    let rest = children.get(align4(header.length)..).unwrap_or_default();
    Some((Block { header, bytes }, rest))
}

/// Parses the version document of an executable.
///
/// The document holds the fixed version of the file and the string table
/// with the version that the installer wrote.
fn parse_version_document(document: &[u8]) -> Option<String> {
    let (root, _) = next_block(document)?;
    let fixed = root
        .value()
        .get(..root.header.value_length.min(52))
        .unwrap_or_default();

    let mut version = None;
    let mut children = root.children();
    while let Some((block, rest)) = next_block(children) {
        children = rest;
        if block.header.key == "StringFileInfo" {
            version = string_version(&block);
        }
    }

    version.or_else(|| fixed_version(fixed))
}

/// Reads the `FileVersion` of the string table of a block.
fn string_version(file_info: &Block<'_>) -> Option<String> {
    let mut tables = file_info.children();
    while let Some((table, rest)) = next_block(tables) {
        tables = rest;
        let mut strings = table.children();
        while let Some((entry, rest)) = next_block(strings) {
            strings = rest;
            if entry.header.key != "FileVersion" {
                continue;
            }
            let length = entry.header.value_length * 2;
            let value = entry.value().get(..length)?;
            let units = value
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .take_while(|character| *character != 0)
                .collect::<Vec<u16>>();
            let text = String::from_utf16_lossy(&units);
            let text = text.trim();
            if !text.is_empty() {
                return Some(text.to_owned());
            }
        }
    }
    None
}

/// The version of the fixed version information of the document.
///
/// The original falls back to the fixed information when the file does not
/// name its version.
fn fixed_version(fixed: &[u8]) -> Option<String> {
    if fixed.len() < 16 {
        return None;
    }
    let file_version_ms = u32::from_le_bytes([fixed[8], fixed[9], fixed[10], fixed[11]]);
    let file_version_ls = u32::from_le_bytes([fixed[12], fixed[13], fixed[14], fixed[15]]);
    let major = file_version_ms >> 16;
    let minor = file_version_ms & 0xffff;
    let build = file_version_ls >> 16;
    let revision = file_version_ls & 0xffff;
    Some(format!("{major}.{minor}.{build}.{revision}"))
}

#[cfg(test)]
mod tests {
    use super::{parse_version_document, BlockHeader};

    /// Builds a version document of the shape that the resource compiler
    /// writes.
    fn document(file_version: &str) -> Vec<u8> {
        /// Writes the name of a block and aligns the value of the block.
        fn push_name(document: &mut Vec<u8>, name: &str) {
            for character in name.encode_utf16() {
                document.extend_from_slice(&character.to_le_bytes());
            }
            document.extend_from_slice(&0_u16.to_le_bytes());
            while !document.len().is_multiple_of(4) {
                document.push(0);
            }
        }

        /// Writes a block into its parent.
        ///
        /// The length of a block does not count the padding that aligns the
        /// next block to a DWORD boundary.
        fn push_block(parent: &mut Vec<u8>, mut block: Vec<u8>) {
            let length = block.len() as u16;
            block[0..2].copy_from_slice(&length.to_le_bytes());
            parent.extend_from_slice(&block);
            while !parent.len().is_multiple_of(4) {
                parent.push(0);
            }
        }

        fn push_string(parent: &mut Vec<u8>, key: &str, value: &str) {
            let units = value.encode_utf16().chain(std::iter::once(0)).count();
            let mut block = Vec::new();
            block.extend_from_slice(&0_u16.to_le_bytes());
            block.extend_from_slice(&(units as u16).to_le_bytes());
            block.extend_from_slice(&1_u16.to_le_bytes());
            push_name(&mut block, key);
            for character in value.encode_utf16().chain(std::iter::once(0)) {
                block.extend_from_slice(&character.to_le_bytes());
            }
            push_block(parent, block);
        }

        let mut fixed = vec![0_u8; 52];
        fixed[0..4].copy_from_slice(&0xFEEF04BD_u32.to_le_bytes());
        fixed[8..12].copy_from_slice(&0x0001_0001_u32.to_le_bytes());
        fixed[12..16].copy_from_slice(&0x0005_0000_u32.to_le_bytes());

        let mut strings = Vec::new();
        push_string(&mut strings, "CompanyName", "efbX");
        push_string(&mut strings, "FileVersion", file_version);
        push_string(&mut strings, "ProductVersion", file_version);

        let mut table = Vec::new();
        table.extend_from_slice(&0_u16.to_le_bytes());
        table.extend_from_slice(&0_u16.to_le_bytes());
        table.extend_from_slice(&1_u16.to_le_bytes());
        push_name(&mut table, "040904B0");
        table.extend_from_slice(&strings);
        let table_length = table.len() as u16;
        table[0..2].copy_from_slice(&table_length.to_le_bytes());

        let mut file_info = Vec::new();
        file_info.extend_from_slice(&0_u16.to_le_bytes());
        file_info.extend_from_slice(&0_u16.to_le_bytes());
        file_info.extend_from_slice(&1_u16.to_le_bytes());
        push_name(&mut file_info, "StringFileInfo");
        file_info.extend_from_slice(&table);
        let file_info_length = file_info.len() as u16;
        file_info[0..2].copy_from_slice(&file_info_length.to_le_bytes());

        let mut root = Vec::new();
        root.extend_from_slice(&0_u16.to_le_bytes());
        root.extend_from_slice(&(fixed.len() as u16).to_le_bytes());
        root.extend_from_slice(&0_u16.to_le_bytes());
        push_name(&mut root, "VS_VERSION_INFO");
        root.extend_from_slice(&fixed);
        root.extend_from_slice(&file_info);
        let root_length = root.len() as u16;
        root[0..2].copy_from_slice(&root_length.to_le_bytes());
        root
    }

    #[test]
    fn reads_the_named_version_of_the_document() {
        assert_eq!(
            parse_version_document(&document("1.1.5")).as_deref(),
            Some("1.1.5")
        );
    }

    #[test]
    fn falls_back_to_the_fixed_version_of_the_document() {
        let mut document = document("1.1.5");
        // Rename the string so that the document no longer names a version.
        let needle = "FileVersion".encode_utf16().collect::<Vec<u16>>();
        let mut replacement = None;
        for index in 0..document.len() / 2 {
            let start = index * 2;
            let candidate = document[start..start + needle.len() * 2]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect::<Vec<u16>>();
            if candidate == needle {
                replacement = Some(start);
                break;
            }
        }
        let start = replacement.expect("the document names a version");
        document[start..start + 2].copy_from_slice(&0x0058_u16.to_le_bytes());
        assert_eq!(
            parse_version_document(&document).as_deref(),
            Some("1.1.5.0")
        );
    }

    #[test]
    fn reads_the_header_of_a_block() {
        let document = document("1.1.5");
        let header = BlockHeader::read(&document).expect("the header of the root");
        assert_eq!(header.key, "VS_VERSION_INFO");
        assert_eq!(header.length, document.len());
        assert_eq!(header.value_length, 52);
    }

    #[test]
    #[ignore = "reads the version of the installed efbX application"]
    fn reads_the_version_of_the_installed_application() {
        let root = std::path::Path::new(r"C:\Program Files\efbX\efbFiles");
        let version = super::installed_efbx_version(Some(root));
        assert_eq!(version.as_deref(), Some("1.1.5"));
    }
}
