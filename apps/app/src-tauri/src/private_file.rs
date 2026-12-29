//! Files of the device's own, beside its key.

use std::path::Path;

/// [`write_blocking`], off the async threads. What it has begun it finishes,
/// whether or not the caller still waits for it.
pub async fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let (path, bytes) = (path.to_owned(), bytes.to_owned());
    tokio::task::spawn_blocking(move || write_blocking(&path, &bytes))
        .await
        .map_err(std::io::Error::other)?
}

/// Writes `bytes` to `path` where only this user can read it. The file is
/// written aside and renamed, so failing, or a crash, leaves the old one and
/// never half of a new one. Its directory is made if there is none.
pub fn write_blocking(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let aside = path.with_extension("json.new");
    let mut file = options.open(&aside)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(aside, path)
}
