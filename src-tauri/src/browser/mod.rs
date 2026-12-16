//! The browser agents use to try their app end to end: a headless Chrome that Vixen
//! downloads into its own folder the first time it's needed (`install`). Settings shows
//! whether it's there and lets the user download or remove it.

pub mod install;

use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// What Settings shows about the browser.
#[derive(Debug, Clone, Default, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct BrowserStatus {
    /// The installed version, if there is one.
    pub version: Option<String>,
    /// How far a download is, from 0 to 100, while one runs.
    pub downloading: Option<u8>,
    /// Why the last download failed.
    pub error: Option<String>,
}

/// Tells the window the status changed.
pub type Announce = Arc<dyn Fn(&BrowserStatus) + Send + Sync>;

pub struct Browser {
    /// Where versions are unpacked, one folder each.
    dir: PathBuf,
    /// Google's list of versions; tests point it at a local server.
    index_url: String,
    web: reqwest::Client,
    status: Mutex<BrowserStatus>,
    announce: Announce,
    /// One download at a time: agents that need the browser together wait for the same one.
    installing: tokio::sync::Mutex<()>,
}

impl Browser {
    pub fn new(dir: PathBuf, announce: Announce) -> Arc<Self> {
        Self::with_index(dir, install::INDEX_URL.to_string(), announce)
    }

    pub fn with_index(dir: PathBuf, index_url: String, announce: Announce) -> Arc<Self> {
        let status = BrowserStatus { version: install::installed(&dir).map(|(version, _)| version), ..BrowserStatus::default() };
        let web = reqwest::Client::builder().user_agent(concat!("Vixen/", env!("CARGO_PKG_VERSION"))).build().unwrap_or_default();
        Arc::new(Self { dir, index_url, web, status: Mutex::new(status), announce, installing: tokio::sync::Mutex::new(()) })
    }

    pub fn status(&self) -> BrowserStatus {
        self.status.lock().unwrap().clone()
    }

    fn set_status(&self, change: impl FnOnce(&mut BrowserStatus)) {
        let status = {
            let mut status = self.status.lock().unwrap();
            let before = status.clone();
            change(&mut status);
            (*status != before).then(|| status.clone())
        };
        if let Some(status) = status {
            (self.announce)(&status);
        }
    }

    /// Download the current version, unless it's already installed.
    pub async fn install(&self) -> Result<PathBuf, String> {
        let _one_at_a_time = self.installing.lock().await;
        self.set_status(|status| {
            status.downloading = Some(0);
            status.error = None;
        });
        let result = install::install(&self.web, &self.dir, &self.index_url, |so_far, total| {
            let percent = total.filter(|total| *total > 0).map(|total| so_far.saturating_mul(100) / total).unwrap_or(0);
            let percent = u8::try_from(percent.min(100)).unwrap_or(100);
            self.set_status(|status| status.downloading = Some(percent));
        })
        .await;
        match result {
            Ok((version, program)) => {
                self.set_status(|status| {
                    *status = BrowserStatus { version: Some(version), downloading: None, error: None };
                });
                Ok(program)
            }
            Err(error) => {
                self.set_status(|status| {
                    status.downloading = None;
                    status.error = Some(error.clone());
                });
                Err(error)
            }
        }
    }

    /// Delete the downloaded browser. Agents download it again when they next need it.
    pub async fn remove(&self) -> Result<(), String> {
        let _not_while_installing = self.installing.lock().await;
        if self.dir.exists() {
            std::fs::remove_dir_all(&self.dir).map_err(|e| format!("Couldn't remove the browser: {e}"))?;
        }
        self.set_status(|status| *status = BrowserStatus::default());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_failed_download_is_reported_and_removing_clears_the_status() {
        let dir = std::env::temp_dir().join(format!("vixen-browser-status-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let heard = Arc::new(Mutex::new(Vec::new()));
        let seen = heard.clone();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let browser = Browser::with_index(dir.clone(), format!("http://{address}/index.json"), Arc::new(move |status: &BrowserStatus| seen.lock().unwrap().push(status.clone())));
        assert_eq!(browser.status(), BrowserStatus::default());

        let error = browser.install().await.unwrap_err();
        let heard_now = heard.lock().unwrap().clone();
        assert_eq!(heard_now.first().and_then(|status| status.downloading), Some(0), "the window hears the download start");
        assert_eq!(browser.status().error.as_deref(), Some(error.as_str()));
        assert_eq!(browser.status().downloading, None);

        browser.remove().await.unwrap();
        assert_eq!(browser.status(), BrowserStatus::default());
    }
}
