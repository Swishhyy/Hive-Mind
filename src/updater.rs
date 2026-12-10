use anyhow::{bail, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const RELEASES: &str = "https://api.github.com/repos/Swishhyy/Hive-Mind/releases";
const DOWNLOAD_PREFIX: &str = "https://github.com/Swishhyy/Hive-Mind/releases/download/";
const INSTALLER: &str = "Hive-Mind-Setup.exe";
const MAX_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
    size: u64,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    body: Option<String>,
    draft: bool,
    assets: Vec<Asset>,
}

pub struct Update {
    pub name: String,
    asset: Asset,
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent("Hive-Mind-Updater")
        .timeout(std::time::Duration::from_secs(120))
        .build()?)
}

pub async fn check() -> Result<Option<Update>> {
    let current: u64 = option_env!("HIVE_BUILD_NUMBER")
        .context("Update checks require a GitHub-built installer")?
        .parse()?;
    let releases: Vec<Release> = client()?.get(RELEASES).timeout(std::time::Duration::from_secs(8)).send().await?.error_for_status()?.json().await?;
    let latest = releases.into_iter().filter_map(|release| {
        if release.draft || !release.tag_name.starts_with("beta-") {
            return None;
        }
        let build = release.body.as_deref()?.lines()
            .find_map(|line| line.strip_prefix("Hive-Mind build: "))?.trim().parse::<u64>().ok()?;
        let asset = release.assets.into_iter().find(|asset| asset.name == INSTALLER)?;
        Some((build, Update { name: release.tag_name, asset }))
    }).filter(|(build, _)| *build > current).max_by_key(|(build, _)| *build);
    Ok(latest.map(|(_, update)| update))
}

pub async fn download(update: Update) -> Result<std::path::PathBuf> {
    let asset = update.asset;
    let expected = asset.digest.as_deref().and_then(|value| value.strip_prefix("sha256:"))
        .context("GitHub did not provide an installer checksum")?;
    let url = format!("{DOWNLOAD_PREFIX}{}/{INSTALLER}", update.name);
    if asset.browser_download_url != url || asset.size == 0 || asset.size > MAX_BYTES {
        bail!("Unexpected update asset");
    }
    let mut response = client()?.get(url).send().await?.error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() as u64 + chunk.len() as u64 > asset.size {
            bail!("Installer exceeded the advertised size");
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() as u64 != asset.size || !format!("{:x}", Sha256::digest(&bytes)).eq_ignore_ascii_case(expected) {
        bail!("Installer checksum or size did not match GitHub metadata");
    }
    let dir = std::env::temp_dir().join(format!("hive-update-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir)?;
    let path = dir.join(INSTALLER);
    std::fs::write(&path, bytes)?;
    Ok(path)
}
