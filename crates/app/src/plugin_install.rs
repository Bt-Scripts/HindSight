use anyhow::{Context, Result, bail};
use std::path::PathBuf;

use crate::shell;

include!(concat!(env!("OUT_DIR"), "/assets.rs"));

const PACKAGE_NAME: &str = "com.hindsight.replay.streamDeckPlugin";

pub fn is_bundled() -> bool {
    !STREAM_DECK_PLUGIN.is_empty()
}

pub fn install() -> Result<PathBuf> {
    if !is_bundled() {
        bail!("This build of Hindsight does not include the Stream Deck plugin.");
    }
    let dir = std::env::temp_dir().join("Hindsight");
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join(PACKAGE_NAME);
    std::fs::write(&path, STREAM_DECK_PLUGIN).with_context(|| format!("writing {}", path.display()))?;
    shell::open_path(&path).context("Stream Deck did not open the plugin. Is the Stream Deck app installed?")?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_package_is_a_zip_when_present() {
        if is_bundled() {
            assert_eq!(&STREAM_DECK_PLUGIN[..2], b"PK");
        }
    }
}
