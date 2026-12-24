//! The files that a client may use.

use std::collections::BTreeMap;
use std::fmt;

/// The largest file that is read, in bytes.
pub const LARGEST: u64 = 256 * 1024 * 1024;

/// Files with a name and without folders. The host decides where they are.
pub trait Files {
    /// The names of all files, in order.
    fn list(&self) -> Result<Vec<String>, FileError>;

    /// The content of a file.
    fn read(&self, name: &str) -> Result<Vec<u8>, FileError>;

    /// Writes a new file. It never replaces another one.
    fn create(&mut self, name: &str, content: &[u8]) -> Result<(), FileError>;
}

/// Why a file cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileError {
    /// The name has folders, or is not a name.
    Name(String),
    /// There is no such file.
    Missing(String),
    /// There is a file already.
    Exists(String),
    /// The file is larger than the limit.
    TooLarge(String),
    /// Something else went wrong.
    Other(String),
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Name(name) => write!(f, "`{name}` is not the name of a file without folders"),
            Self::Missing(name) => write!(f, "there is no file `{name}`; see `list_files`"),
            Self::Exists(name) => {
                write!(
                    f,
                    "there is a file `{name}` already, and it is not replaced"
                )
            }
            Self::TooLarge(name) => write!(f, "`{name}` has more than {LARGEST} bytes"),
            Self::Other(problem) => f.write_str(problem),
        }
    }
}

impl std::error::Error for FileError {}

/// Files in memory, for tests and for hosts without a file system.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Memory(pub BTreeMap<String, Vec<u8>>);

impl Files for Memory {
    fn list(&self) -> Result<Vec<String>, FileError> {
        Ok(self.0.keys().cloned().collect())
    }

    fn read(&self, name: &str) -> Result<Vec<u8>, FileError> {
        let found = self.0.get(name).cloned();
        found.ok_or_else(|| FileError::Missing(name.to_owned()))
    }

    fn create(&mut self, name: &str, content: &[u8]) -> Result<(), FileError> {
        if self.0.contains_key(name) {
            return Err(FileError::Exists(name.to_owned()));
        }
        self.0.insert(name.to_owned(), content.to_vec());
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use folder::Folder;

#[cfg(not(target_arch = "wasm32"))]
mod folder {
    use std::fs::{self, File, OpenOptions};
    use std::io::{self, ErrorKind, Read, Write};
    use std::path::{Component, Path, PathBuf};

    use super::{FileError, Files, LARGEST};

    /// One folder of the computer. Nothing outside of it can be read or written, not even
    /// through a symbolic link.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Folder {
        path: PathBuf,
    }

    impl Folder {
        /// Uses a folder that exists.
        pub fn new(path: &Path) -> io::Result<Self> {
            let path = path.canonicalize()?;
            if !path.is_dir() {
                return Err(io::Error::from(ErrorKind::NotADirectory));
            }
            Ok(Self { path })
        }

        fn path(&self, name: &str) -> Result<PathBuf, FileError> {
            let mut parts = Path::new(name).components();
            let is_plain = matches!(
                (parts.next(), parts.next()),
                (Some(Component::Normal(part)), None) if part == name
            );
            // The other separator, and the streams and drives of Windows.
            if !is_plain || name.contains(['/', '\\', ':', '\0']) {
                return Err(FileError::Name(name.to_owned()));
            }
            Ok(self.path.join(name))
        }
    }

    fn explain(name: &str, error: &io::Error) -> FileError {
        match error.kind() {
            ErrorKind::NotFound => FileError::Missing(name.to_owned()),
            ErrorKind::AlreadyExists => FileError::Exists(name.to_owned()),
            _ => FileError::Other(format!("`{name}`: {error}")),
        }
    }

    impl Files for Folder {
        fn list(&self) -> Result<Vec<String>, FileError> {
            let entries = fs::read_dir(&self.path);
            let entries = entries.map_err(|error| explain("the folder", &error))?;
            let files = entries.flatten().filter(|entry| {
                let kind = entry.file_type();
                kind.is_ok_and(|kind| kind.is_file())
            });
            let names = files.filter_map(|file| file.file_name().into_string().ok());
            let mut names: Vec<String> = names.filter(|name| !name.starts_with('.')).collect();
            names.sort();
            Ok(names)
        }

        fn read(&self, name: &str) -> Result<Vec<u8>, FileError> {
            let path = self.path(name)?;
            let explained = |error: io::Error| explain(name, &error);
            // Not `metadata`, which would follow a link.
            if !fs::symlink_metadata(&path).map_err(explained)?.is_file() {
                return Err(FileError::Missing(name.to_owned()));
            }
            let mut content = Vec::new();
            let file = File::open(&path).map_err(explained)?;
            let read = file.take(LARGEST + 1).read_to_end(&mut content);
            if read.map_err(explained)? as u64 > LARGEST {
                return Err(FileError::TooLarge(name.to_owned()));
            }
            Ok(content)
        }

        fn create(&mut self, name: &str, content: &[u8]) -> Result<(), FileError> {
            let path = self.path(name)?;
            let explained = |error: io::Error| explain(name, &error);
            // It fails if there is anything with this name, also a link.
            let file = OpenOptions::new().write(true).create_new(true).open(path);
            file.and_then(|mut file| file.write_all(content))
                .map_err(explained)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn nothing_outside_the_folder_is_reached() -> io::Result<()> {
            let base = std::env::temp_dir().join(format!("slicerin-mcp-{}", std::process::id()));
            let inside = base.join("inside");
            fs::create_dir_all(&inside)?;
            fs::write(base.join("secret.txt"), "secret")?;
            fs::write(inside.join("part.stl"), "part")?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(base.join("secret.txt"), inside.join("link.txt"))?;
            let mut folder = Folder::new(&inside)?;

            assert_eq!(folder.list(), Ok(vec!["part.stl".to_owned()]));
            assert_eq!(folder.read("part.stl"), Ok(b"part".to_vec()));
            let absolute = base.join("secret.txt");
            let absolute = absolute.to_string_lossy();
            let names = [
                "../secret.txt",
                "",
                ".",
                "..",
                "a/b",
                "a\\b",
                "C:x",
                &absolute,
            ];
            for name in names {
                let wrong = Err(FileError::Name(name.to_owned()));
                assert_eq!(folder.read(name), wrong, "{name}");
                assert!(folder.create(name, b"").is_err(), "{name}");
            }
            assert!(folder.read("link.txt").is_err());
            assert!(folder.create("link.txt", b"changed").is_err());

            assert_eq!(folder.create("new.gcode", b"G28"), Ok(()));
            let again = folder.create("new.gcode", b"other");
            assert_eq!(again, Err(FileError::Exists("new.gcode".to_owned())));
            assert_eq!(fs::read(inside.join("new.gcode"))?, b"G28");
            assert_eq!(fs::read(base.join("secret.txt"))?, b"secret");
            fs::remove_dir_all(base)
        }
    }
}
