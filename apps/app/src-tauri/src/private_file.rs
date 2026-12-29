//! Files of the device's own, beside its key.

use std::path::Path;
use tokio::fs;
use tokio::io::AsyncWriteExt;

/// Writes `bytes` to `path` where only this user can read it. The file is
/// written aside and renamed, so failing, or a crash, leaves the old one and
/// never half of a new one. Its directory is made if there is none.
pub async fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).await?;
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        options.mode(0o600);
    }
    let aside = path.with_extension("json.new");
    let mut file = options.open(&aside).await?;
    file.write_all(bytes).await?;
    file.sync_all().await?;
    fs::rename(aside, path).await?;
    Ok(())
}
