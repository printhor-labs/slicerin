//! Several files as one ZIP archive.
//!
//! # References
//!
//! - [ZIP](https://en.wikipedia.org/wiki/ZIP_(file_format))

use std::io::{self, Cursor, Write};

use zip::CompressionMethod;
use zip::write::{SimpleFileOptions, ZipWriter};

/// Puts files with their names into a compressed archive. The same files always give the same archive, because it has no
/// times.
pub fn write(files: &[(&str, &[u8])]) -> io::Result<Vec<u8>> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, content) in files {
        writer.start_file(*name, options)?;
        writer.write_all(content)?;
    }
    Ok(writer.finish()?.into_inner())
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;

    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn files_come_back() {
        let files: [(&str, &[u8]); 2] = [("a.txt", b"first"), ("b.bin", &[7; 1000])];
        let packed = write(&files).unwrap();
        assert!(packed.len() < 1000 && packed == write(&files).unwrap());
        let mut archive = zip::ZipArchive::new(Cursor::new(packed)).unwrap();
        for (name, content) in files {
            let mut found = Vec::new();
            archive
                .by_name(name)
                .unwrap()
                .read_to_end(&mut found)
                .unwrap();
            assert_eq!(found, content);
        }
    }
}
