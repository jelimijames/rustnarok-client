//! Files as the client reads and writes them: the disk's, or in a browser the web server's (reads) and the browser's own
//! storage (what the client saves).

#[cfg(not(target_arch = "wasm32"))]
pub use std::fs::*;

#[cfg(target_arch = "wasm32")]
pub use web::*;

/// Runs work off the frame: on a thread, or in a browser (which gives us none) at once.
pub fn off_frame(work: impl FnOnce() + Send + 'static) {
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::spawn(work);
    #[cfg(target_arch = "wasm32")]
    work();
}

/// The folder what's saved in a browser goes by: a path under it is a key of the browser's storage.
pub const SAVES: &str = "save";

#[cfg(target_arch = "wasm32")]
mod web {
    use std::io;
    use std::path::Path;

    pub use std::fs::{Metadata, OpenOptions, ReadDir};

    use crate::web;

    fn key(path: &Path) -> Option<String> {
        path.starts_with(super::SAVES).then(|| path.to_string_lossy().replace('\\', "/"))
    }

    fn none<T>(path: &Path) -> io::Result<T> {
        Err(io::Error::new(io::ErrorKind::NotFound, path.to_string_lossy().into_owned()))
    }

    pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
        let path = path.as_ref();
        let found = match key(path) {
            Some(key) => web::saved(&key).map(String::into_bytes),
            None => web::disk(&path.to_string_lossy().replace('\\', "/")),
        };
        found.map_or_else(|| none(path), Ok)
    }

    pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
        String::from_utf8(read(path)?).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    /// Saves text. What isn't (a picture) or isn't the client's own to keep is refused.
    pub fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
        let path = path.as_ref();
        match (key(path), std::str::from_utf8(contents.as_ref())) {
            (Some(key), Ok(text)) => {
                web::save(&key, text);
                Ok(())
            }
            _ => Err(io::ErrorKind::Unsupported.into()),
        }
    }

    pub fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
        if let Some(key) = key(path.as_ref()) {
            web::forget(&key);
        }
        Ok(())
    }

    pub fn create_dir_all(_: impl AsRef<Path>) -> io::Result<()> {
        Ok(())
    }

    pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
        write(to, read(&from)?)?;
        remove_file(from)
    }

    pub fn metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
        none(path.as_ref())
    }

    pub fn read_dir(path: impl AsRef<Path>) -> io::Result<ReadDir> {
        none(path.as_ref())
    }
}
