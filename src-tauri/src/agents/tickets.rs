//! Starting a task from a GitHub issue or a Linear issue: a link in the first message makes
//! Vixen read the issue, give it to the agent, name the task after it, and close it from the
//! pull request.

use std::process::Stdio;

use serde_json::{Value, json};

use super::{Launch, pull_request};

/// Linear's API, unless a test points elsewhere.
pub const LINEAR_API: &str = "https://api.linear.app/graphql";
const MAX_BODY: usize = 8_000;
const MAX_COMMENTS: usize = 20;

/// Linear, as Settings set it up.
#[derive(Debug, Clone, PartialEq)]
pub struct Linear {
    pub key: String,
    pub url: String,
}

/// How much of the issue its first message links to a task reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reading {
    /// The issue and its comments, as when the user pasted the link.
    #[default]
    Everything,
    /// Without comments of people outside the GitHub project, for a task that started on its own.
    MembersOnly,
    /// Nothing: the message quotes text of others, whose links aren't the user's.
    Nothing,
}

/// Whether GitHub says that who wrote something belongs to the project.
pub(super) fn is_member(association: &Value) -> bool {
    matches!(association.as_str(), Some("OWNER" | "MEMBER" | "COLLABORATOR"))
}

/// An issue a message links to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// `https://github.com/OWNER/REPO/issues/N`
    GitHub { url: String, number: u64 },
    /// `https://linear.app/TEAM/issue/ABC-123/…`
    Linear { id: String },
}

/// An issue as the agent gets it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    pub title: String,
    /// What the agent reads with the user's message.
    pub text: String,
    /// The line in the pull request's description that closes the issue.
    pub closes: String,
}

/// The first issue `prompt` links to.
pub fn find(prompt: &str) -> Option<Link> {
    prompt.split_whitespace().map(|word| word.trim_matches(|c: char| matches!(c, '<' | '>' | '(' | ')' | ',' | '.' | '"' | '\''))).find_map(|word| {
        let rest = word.strip_prefix("https://")?;
        let parts: Vec<&str> = rest.split(['?', '#']).next()?.trim_end_matches('/').split('/').collect();
        match parts.as_slice() {
            ["github.com", owner, repo, "issues", number] => {
                let number = number.parse().ok()?;
                Some(Link::GitHub { url: format!("https://github.com/{owner}/{repo}/issues/{number}"), number })
            }
            ["linear.app", _, "issue", id, ..] if is_linear_id(id) => Some(Link::Linear { id: id.to_ascii_uppercase() }),
            _ => None,
        }
    })
}

fn is_linear_id(id: &str) -> bool {
    id.split_once('-')
        .is_some_and(|(team, number)| !team.is_empty() && team.chars().all(|c| c.is_ascii_alphanumeric()) && !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
}

/// Read the issue `link` points at.
pub async fn read(link: &Link, launch: &Launch, linear: Option<&Linear>, reading: Reading) -> Result<Ticket, String> {
    match link {
        Link::GitHub { url, number } => {
            let (url, number, launch) = (url.clone(), *number, launch.clone());
            tokio::task::spawn_blocking(move || github(&launch, &url, number, reading)).await.map_err(|e| e.to_string())?
        }
        Link::Linear { id } => linear_issue(linear.ok_or("To read Linear issues, add a Linear API key on the Settings page.")?, id).await,
    }
}

fn github(launch: &Launch, url: &str, number: u64, reading: Reading) -> Result<Ticket, String> {
    let gh = pull_request::gh(launch)?;
    let output = std::process::Command::new(gh)
        .args(["issue", "view", url, "--json", "title,body,comments"])
        .env_clear()
        .envs(launch.env.clone())
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run gh: {e}"))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(format!("gh couldn't read the issue: {}", error.trim().lines().last().unwrap_or("it failed")));
    }
    let issue: Value = serde_json::from_slice(&output.stdout).map_err(|e| format!("gh answered in a way Vixen can't read: {e}"))?;
    let may_read = |comment: &&Value| reading == Reading::Everything || is_member(&comment["authorAssociation"]);
    let comments = issue["comments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(may_read)
        .map(|comment| (comment["author"]["login"].as_str().unwrap_or("Someone"), comment["body"].as_str().unwrap_or_default()));
    let title = issue["title"].as_str().unwrap_or_default().trim().to_string();
    let text = describe(&format!("GitHub issue #{number}, “{title}” ({url})"), issue["body"].as_str().unwrap_or_default(), comments);
    Ok(Ticket { title, text, closes: format!("Closes {url}") })
}

/// Ask Linear's API. What it says went wrong is in the answer's `errors`.
pub(super) async fn ask_linear(linear: &Linear, query: &str, variables: &Value) -> Result<Value, String> {
    let response = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .unwrap_or_default()
        .post(&linear.url)
        .header("Authorization", &linear.key)
        .json(&json!({ "query": query, "variables": variables }))
        .send()
        .await
        .map_err(|e| format!("Vixen couldn't reach Linear: {e}"))?;
    let status = response.status();
    let body: Value = response.json().await.unwrap_or(Value::Null);
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err("Linear didn't accept the API key. Check it on the Settings page.".into());
    }
    if !status.is_success() && body["errors"].is_null() {
        return Err(format!("Linear answered with an error ({}).", status.as_u16()));
    }
    Ok(body)
}

async fn linear_issue(linear: &Linear, id: &str) -> Result<Ticket, String> {
    let query = "query($id: String!) { issue(id: $id) { identifier title description url comments { nodes { body user { name } } } } }";
    let body = ask_linear(linear, query, &json!({ "id": id })).await?;
    let issue = &body["data"]["issue"];
    if issue.is_null() {
        let reason = body["errors"][0]["message"].as_str().unwrap_or("it isn't there, or the key can't see it");
        return Err(format!("Linear couldn't give Vixen {id}: {reason}."));
    }
    let comments = issue["comments"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|comment| (comment["user"]["name"].as_str().unwrap_or("Someone"), comment["body"].as_str().unwrap_or_default()));
    let (identifier, title) = (issue["identifier"].as_str().unwrap_or(id), issue["title"].as_str().unwrap_or_default().trim().to_string());
    let text =
        describe(&format!("Linear issue {identifier}, “{title}” ({})", issue["url"].as_str().unwrap_or_default()), issue["description"].as_str().unwrap_or_default(), comments);
    Ok(Ticket { title, text, closes: format!("Fixes {identifier}") })
}

/// The issue as the agent reads it after the user's message.
fn describe<'a>(what: &str, body: &str, comments: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let body = clip(body.trim(), MAX_BODY);
    let mut text = format!("The task comes from {what}.\n\n{}", if body.is_empty() { "It has no description." } else { &body });
    let comments: Vec<String> =
        comments.filter(|(_, body)| !body.trim().is_empty()).take(MAX_COMMENTS).map(|(author, body)| format!("- {author}: {}", clip(body.trim(), 1_500))).collect();
    if !comments.is_empty() {
        text.push_str(&format!("\n\nIts comments:\n{}", comments.join("\n")));
    }
    text
}

pub(super) fn clip(text: &str, max: usize) -> String {
    if text.chars().count() > max { format!("{}…", text.chars().take(max).collect::<String>()) } else { text.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_first_github_or_linear_issue_a_message_links_to() {
        assert_eq!(
            find("Fix <https://github.com/acme/app/issues/12#issuecomment-1>, please."),
            Some(Link::GitHub { url: "https://github.com/acme/app/issues/12".into(), number: 12 })
        );
        assert_eq!(find("See https://linear.app/acme/issue/eng-42/fix-login"), Some(Link::Linear { id: "ENG-42".into() }));
        assert_eq!(find("https://github.com/acme/app/pull/7 and https://linear.app/acme/issue/ENG-1"), Some(Link::Linear { id: "ENG-1".into() }), "a pull request isn't an issue");
        assert_eq!(find("Fix the login form"), None);
    }

    #[test]
    fn an_issue_reads_as_its_title_description_and_comments() {
        let text = describe("GitHub issue #12, “Login fails” (u)", "Steps:\n1. Log in", [("ann", "Happens on Safari."), ("bob", " ")].into_iter());
        assert_eq!(text, "The task comes from GitHub issue #12, “Login fails” (u).\n\nSteps:\n1. Log in\n\nIts comments:\n- ann: Happens on Safari.");
        assert!(describe("x", "", std::iter::empty()).ends_with("It has no description."));
    }
}
