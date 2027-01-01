//! Release metadata parsing, repository allowlist, and HTTPS download client.

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::time::Duration;

/// The repository was RamazanKara/Butterpollo until the product became
/// Rubylight. Before the rename only the old name answers; after it, the old
/// name redirects to an API address `client` refuses, so the new one is first.
pub(crate) const REPOSITORIES: [&str; 2] = ["RamazanKara/Rubylight", "RamazanKara/Butterpollo"];
/// Installer names, current first. Releases also carry the old name so that
/// hosts from before the rename find them.
const INSTALLERS: &[&str] = &["rubylight-setup", "butterpollo-setup"];

/// What this copy installs from a release. A Linux copy without a release package never installs
/// anything, so there the names only matter to tests.
fn names(version: &str) -> Vec<String> {
    #[cfg(target_os = "linux")]
    if let Some(format) = super::package::Format::installed() {
        return vec![format.asset(version)];
    }
    if cfg!(target_os = "macos") {
        return vec![format!("rubylight-{version}-macos-arm64.dmg")];
    }
    INSTALLERS
        .iter()
        .map(|prefix| format!("{prefix}-{version}.exe"))
        .collect()
}
pub(super) const MAX_INSTALLER: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Installer {
    pub version: String,
    pub url: String,
    pub digest: String,
    pub size: u64,
}

const GITHUB: &str = "https://api.github.com/repos";

/// The newest releases as GitHub lists them. Without `betas` also the newest full release, however
/// many betas are newer than it.
pub async fn release_list(client: &reqwest::Client, betas: bool) -> Result<Vec<Value>> {
    release_list_of(client, GITHUB, betas).await
}
async fn release_list_of(client: &reqwest::Client, api: &str, betas: bool) -> Result<Vec<Value>> {
    let Some(Value::Array(mut list)) = releases(client, api, "?per_page=30").await? else {
        bail!("GitHub sent no list of releases");
    };
    if !betas
        && let Some(full) = releases(client, api, "/latest").await?
        && !list
            .iter()
            .any(|known| known["tag_name"] == full["tag_name"])
    {
        list.push(full);
    }
    Ok(list)
}

/// The published release `tag`.
#[cfg(target_os = "linux")]
pub(super) async fn tagged_release(client: &reqwest::Client, tag: &str) -> Result<Value> {
    tagged_release_of(client, GITHUB, tag).await
}
#[cfg(target_os = "linux")]
async fn tagged_release_of(client: &reqwest::Client, api: &str, tag: &str) -> Result<Value> {
    // It comes from the caller of `rubylight-update` and goes into an address.
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b".-+".contains(&byte);
    if !tag.bytes().all(plain) {
        bail!("invalid release version");
    }
    releases(client, api, &format!("/tags/{tag}"))
        .await?
        .filter(|release| release["tag_name"] == tag && release["draft"] != true)
        .context("GitHub lists no such release")
}

/// GitHub's answer about the releases, from the first repository name it knows; `None` when neither
/// has what was asked for.
async fn releases(client: &reqwest::Client, api: &str, asked: &str) -> Result<Option<Value>> {
    for repository in REPOSITORIES {
        let mut response = client
            .get(format!("{api}/{repository}/releases{asked}"))
            .send()
            .await?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            continue;
        }
        response = response.error_for_status()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
                bail!("release response exceeds the limit");
            }
            bytes.extend_from_slice(&chunk);
        }
        return Ok(Some(serde_json::from_slice(&bytes)?));
    }
    Ok(None)
}

pub fn installer(release: &Value) -> Result<Installer> {
    named_installer(release, names)
}

pub(super) fn named_installer(
    release: &Value,
    names: impl Fn(&str) -> Vec<String>,
) -> Result<Installer> {
    let tag = release["tag_name"]
        .as_str()
        .context("release has no version")?;
    let version = tag.trim_start_matches('v');
    if version.is_empty()
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
    {
        bail!("invalid release version");
    }
    let assets = release["assets"]
        .as_array()
        .context("release has no assets")?;
    let (name, asset) = names(version)
        .into_iter()
        .find_map(|name| {
            let asset = assets.iter().find(|asset| asset["name"] == name)?;
            Some((name, asset))
        })
        .context("release has no installer for this PC")?;
    let url = REPOSITORIES
        .iter()
        .map(|repository| format!("https://github.com/{repository}/releases/download/{tag}/{name}"))
        .find(|url| asset["browser_download_url"] == *url)
        .context("installer is not from the Rubylight release repository")?;
    let digest = asset["digest"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("GitHub has not supplied a SHA-256 digest for this installer")?;
    let size = asset["size"]
        .as_u64()
        .filter(|s| *s > 0 && *s <= MAX_INSTALLER)
        .context("installer size is invalid")?;
    Ok(Installer {
        version: tag.into(),
        url,
        digest: digest.to_ascii_lowercase(),
        size,
    })
}

pub fn client(timeout: Duration) -> Result<reqwest::Client> {
    client_with(Some(timeout))
}
/// The release client, with a deadline for each whole request or none (`None`, for the
/// installer download, which [`idle`] limits instead).
pub(super) fn client_with(timeout: Option<Duration>) -> Result<reqwest::Client> {
    let mut builder = crate::outbound::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(15));
    if let Some(timeout) = timeout {
        builder = builder.timeout(timeout);
    }
    Ok(builder
        .user_agent("Rubylight")
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let url = attempt.url();
            if attempt.previous().len() < 5
                && url.scheme() == "https"
                && matches!(
                    url.host_str(),
                    Some(
                        "github.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                    )
                )
            {
                attempt.follow()
            } else {
                attempt.error("unexpected release download redirect")
            }
        }))
        .build()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::BTreeMap,
        io::{Read, Write},
    };

    /// Answers like GitHub from `pages`, by path, on this PC.
    fn github(pages: BTreeMap<String, Value>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut asked = [0; 4096];
                let length = stream.read(&mut asked).unwrap();
                let asked = String::from_utf8_lossy(&asked[..length]).into_owned();
                let path = asked.split(' ').nth(1).unwrap_or_default();
                let (status, body) = match pages.get(path) {
                    Some(page) => ("200 OK", page.to_string()),
                    None => ("404 Not Found", "{}".into()),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        address
    }
    fn release(tag: &str) -> Value {
        serde_json::json!({"tag_name": tag, "prerelease": tag.contains('-'), "draft": false})
    }

    #[tokio::test]
    async fn the_newest_full_release_is_found_behind_any_number_of_betas() -> Result<()> {
        let page = |path: &str| format!("/{}/releases{path}", REPOSITORIES[0]);
        let betas: Vec<_> = (1..=30)
            .rev()
            .map(|n| release(&format!("v9.0.1-beta.{n}")))
            .collect();
        let client = reqwest::Client::builder().no_proxy().build()?;
        let api = github(BTreeMap::from([
            (page("?per_page=30"), betas.into()),
            (page("/latest"), release("v9.0.0")),
            (page("/tags/v9.0.0"), release("v9.0.0")),
        ]));
        let list = release_list_of(&client, &api, false).await?;
        assert_eq!(list.last().unwrap()["tag_name"], "v9.0.0");
        assert_eq!(release_list_of(&client, &api, true).await?.len(), 30);
        // The one for root asks for the version itself.
        #[cfg(target_os = "linux")]
        {
            let found = tagged_release_of(&client, &api, "v9.0.0").await?;
            assert_eq!(found["tag_name"], "v9.0.0");
            for other in ["v9.0.1", "../latest", "v9.0.0?a", "", ".."] {
                assert!(
                    tagged_release_of(&client, &api, other).await.is_err(),
                    "{other}"
                );
            }
        }
        // Listed already: not twice.
        let api = github(BTreeMap::from([
            (page("?per_page=30"), vec![release("v9.0.0")].into()),
            (page("/latest"), release("v9.0.0")),
        ]));
        assert_eq!(release_list_of(&client, &api, false).await?.len(), 1);
        Ok(())
    }
}
