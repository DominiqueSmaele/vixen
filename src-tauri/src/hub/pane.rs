//! The browser pane of a task: opening it on the task's app, and telling which of the app's
//! requests made the page. How the pane shows a page is in `crate::browser::pane`.

use super::{Hub, browser::address};
use crate::browser::page::Page;
use crate::browser::pane::{PickedElement, owner};
use crate::browser::size::Device;
use crate::runtime_context::Report;
use std::sync::Arc;

/// What a pane without a tab answers.
const NOT_OPEN: &str = "This page was closed. Open it again.";

impl Hub {
    /// Open task `id`'s browser pane at `url`, laid out for its size. Without a `url` it keeps
    /// the page it has, or opens the task's app. The app is started first if it isn't running.
    pub async fn open_pane(&self, id: &str, url: Option<&str>, width: u32, height: u32, device: Device) -> Result<(), String> {
        let browser = self.browser().ok_or("The browser isn't available in this Vixen.")?;
        let agents = self.agents().ok_or("Vixen is still starting. Try again in a moment.")?;
        let app = agents.agent(id)?.env.url();
        if agents.is_archived(id) {
            return Err("This task is archived. Restore it to open its app.".into());
        }
        let url = url.map(str::trim).filter(|url| !url.is_empty());
        if url.is_none()
            && let Some(tab) = browser.open_tab(&owner(id))
        {
            return tab.resize(width, height, device).await;
        }
        let url = match url {
            Some(url) => address(url, app.as_deref())?,
            None => format!("{}/", app.as_deref().ok_or("This task's app has no address. Type one above.")?),
        };
        if app.is_some_and(|app| is_on(&url, &app)) {
            agents.preview(id).await?;
        }
        let tab = browser.tab(&owner(id)).await?;
        // Archived or removed while its app started: nobody would close this tab any more.
        if agents.agent(id).is_err() || agents.is_archived(id) {
            self.close_pane(id).await;
            return Err("This task is archived. Restore it to open its app.".into());
        }
        tab.show();
        tab.resize(width, height, device).await?;
        tab.go_to(&url).await
    }

    /// The tab in task `id`'s browser pane.
    pub fn pane(&self, id: &str) -> Result<Arc<Page>, String> {
        self.browser().and_then(|browser| browser.open_tab(&owner(id))).ok_or_else(|| NOT_OPEN.into())
    }

    /// The element at a place in the pane, with the request that made its page.
    pub async fn inspect_pane(&self, id: &str, x: f64, y: f64) -> Result<Option<PickedElement>, String> {
        let Some(mut element) = self.pane(id)?.inspect(x, y).await? else { return Ok(None) };
        let app = self.agents().and_then(|agents| agents.agent(id).ok()).and_then(|agent| agent.env.url());
        element.request = app.filter(|app| is_on(&element.url, app)).and_then(|app| request_for(&self.runtime.list(id), &element.url[app.len()..]));
        Ok(Some(element))
    }

    /// Close task `id`'s pane for good, forgetting its cookies.
    pub async fn close_pane(&self, id: &str) {
        if let Some(browser) = self.browser() {
            browser.close_tab(&owner(id)).await;
        }
    }
}

/// Whether `url` is a page of the app at `app`, not one that only starts alike, as port 80010 does.
fn is_on(url: &str, app: &str) -> bool {
    url.strip_prefix(app).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
}

/// The newest of `reports`, which are newest first, that answered the page at `path`.
fn request_for(reports: &[Report], path: &str) -> Option<String> {
    let path = path.split('#').next().unwrap_or_default();
    let path = if path.is_empty() { "/" } else { path };
    reports.iter().find(|report| report.kind == "request" && report.url == path).map(|report| report.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pages_of_the_app_itself_start_it() {
        let app = "http://127.0.0.1:8001";
        assert!(is_on("http://127.0.0.1:8001", app) && is_on("http://127.0.0.1:8001/cart", app) && is_on("http://127.0.0.1:8001?a=1", app));
        assert!(!is_on("http://127.0.0.1:80010/", app) && !is_on("https://example.com/", app));
    }

    #[test]
    fn a_page_is_matched_with_the_newest_request_that_made_it() {
        let report = |id: &str, kind: &str, url: &str| Report { id: id.into(), kind: kind.into(), url: url.into(), ..Report::default() };
        let reports = [report("4", "job", "/cart"), report("3", "request", "/api/items"), report("2", "request", "/cart"), report("1", "request", "/cart")];
        assert_eq!(request_for(&reports, "/cart#total").as_deref(), Some("2"));
        assert_eq!(request_for(&reports, "/orders"), None);
        assert_eq!(request_for(&[report("9", "request", "/")], "").as_deref(), Some("9"));
    }
}
