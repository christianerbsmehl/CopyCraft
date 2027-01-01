//! One file for each address: the address in the first line, then the answer.

use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use sha1::{Digest, Sha1};

fn path(folder: &Path, url: &str) -> PathBuf {
    let name = Sha1::digest(url.as_bytes());
    let name: String = name.iter().map(|byte| format!("{byte:02x}")).collect();
    folder.join(name)
}

pub fn store(folder: &Path, url: &str, body: &[u8]) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(url.as_bytes())?;
    file.write_all(b"\n")?;
    file.write_all(body)?;
    file.persist(path(folder, url))?;
    Ok(())
}

pub fn load(folder: &Path, url: &str, keep: Duration, max_bytes: usize) -> Option<Vec<u8>> {
    let file = fs::File::open(path(folder, url)).ok()?;
    // A file from the future is as good as a stale one.
    let age = file.metadata().ok()?.modified().ok()?.elapsed().ok()?;
    if age >= keep {
        return None;
    }
    let most = url.len() + 1 + max_bytes;
    let mut content = Vec::new();
    file.take(most as u64 + 1).read_to_end(&mut content).ok()?;
    if content.len() > most {
        return None;
    }
    let body = content.strip_prefix(url.as_bytes())?.strip_prefix(b"\n")?;
    Some(body.to_vec())
}
