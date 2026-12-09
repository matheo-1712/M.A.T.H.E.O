//! Surveille des dépôts GitHub et repère les nouvelles issues ouvertes par d'autres personnes.
//!
//! Cette crate ne connaît pas Telegram : elle renvoie seulement des textes prêts à envoyer.
//! C'est le planificateur (`matheo-scheduler`) qui décide quand vérifier et où envoyer.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::Deserialize;

/// Nombre d'issues lues à chaque vérification (les plus récentes d'abord).
const PAR_PAGE: u32 = 30;

/// Ce qu'il faut pour surveiller GitHub, lu depuis le `.env`.
pub struct Settings {
    /// Ton pseudo GitHub : tes propres issues sont ignorées.
    pub username: String,
    /// Les dépôts à surveiller, au format `proprietaire/depot`.
    pub repos: Vec<String>,
    /// Token GitHub (facultatif) : sans lui, GitHub limite à 60 requêtes par heure.
    pub token: Option<String>,
}

/// Surveille les dépôts et se souvient de la dernière issue vue sur chacun.
#[derive(Clone)]
pub struct GithubWatcher {
    client: reqwest::Client,
    settings: Arc<Settings>,
    /// Pour chaque dépôt, le plus grand numéro d'issue déjà vu.
    last_seen: Arc<Mutex<HashMap<String, u64>>>,
}

/// Une issue telle que l'API GitHub la renvoie (seulement les champs utiles).
#[derive(Deserialize)]
struct Issue {
    number: u64,
    title: String,
    html_url: String,
    user: User,
    #[serde(default)]
    labels: Vec<Label>,
    /// Présent uniquement si c'est en fait une pull request.
    pull_request: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct User {
    login: String,
    /// "User" pour une personne, "Bot" pour dependabot & co.
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct Label {
    name: String,
}

impl GithubWatcher {
    pub fn new(settings: Settings) -> GithubWatcher {
        GithubWatcher {
            client: reqwest::Client::new(),
            settings: Arc::new(settings),
            last_seen: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Vérifie tous les dépôts et renvoie un message par nouvelle issue.
    ///
    /// Au tout premier passage sur un dépôt, on retient seulement où on en est,
    /// sans rien renvoyer : sinon chaque démarrage enverrait les 30 dernières issues.
    pub async fn check(&self) -> Vec<String> {
        let mut messages = Vec::new();
        for repo in &self.settings.repos {
            let issues = match self.fetch_issues(repo).await {
                Ok(issues) => issues,
                Err(error) => {
                    log::error!("Lecture des issues de {repo} impossible : {error:#}");
                    continue; // On passe au dépôt suivant.
                }
            };

            let mut last_seen = self.last_seen.lock().unwrap();
            let previous = last_seen.get(repo).copied();
            let (fresh, newest) = new_issues(issues, previous, &self.settings.username);
            last_seen.insert(repo.clone(), newest);
            messages.extend(fresh.iter().map(|issue| format_issue(repo, issue)));
        }
        messages
    }

    /// Demande à GitHub les dernières issues (et pull requests) d'un dépôt.
    async fn fetch_issues(&self, repo: &str) -> anyhow::Result<Vec<Issue>> {
        let url = format!(
            "https://api.github.com/repos/{repo}/issues?state=all&sort=created&direction=desc&per_page={PAR_PAGE}"
        );
        let mut request = self
            .client
            .get(url)
            .header("User-Agent", "matheo-bot") // GitHub refuse les requêtes sans User-Agent.
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(token) = &self.settings.token {
            request = request.bearer_auth(token);
        }

        let issues = request.send().await?.error_for_status()?.json().await?;
        Ok(issues)
    }
}

/// Garde les issues plus récentes que `previous`, ouvertes par quelqu'un d'autre que `me`.
/// Renvoie aussi le plus grand numéro vu, à retenir pour la prochaine fois.
fn new_issues(issues: Vec<Issue>, previous: Option<u64>, me: &str) -> (Vec<Issue>, u64) {
    let newest = issues
        .iter()
        .map(|issue| issue.number)
        .max()
        .unwrap_or(0)
        .max(previous.unwrap_or(0));

    // Premier passage : on se contente de mémoriser.
    let Some(previous) = previous else {
        return (Vec::new(), newest);
    };

    let mut fresh: Vec<Issue> = issues
        .into_iter()
        .filter(|issue| issue.number > previous)
        .filter(|issue| issue.pull_request.is_none())
        .filter(|issue| !issue.user.login.eq_ignore_ascii_case(me))
        .filter(|issue| issue.user.kind != "Bot")
        .collect();
    fresh.sort_by_key(|issue| issue.number); // De la plus ancienne à la plus récente.
    (fresh, newest)
}

/// Une issue ressemble-t-elle à un rapport de bug ?
fn is_bug(issue: &Issue) -> bool {
    let title = issue.title.to_lowercase();
    issue.labels.iter().any(|label| label.name.to_lowercase().contains("bug"))
        || ["bug", "crash"].iter().any(|word| title.contains(word))
}

/// Construit le texte envoyé sur Telegram.
fn format_issue(repo: &str, issue: &Issue) -> String {
    let header = if is_bug(issue) {
        format!("🐛 Rapport de bug sur {repo}")
    } else {
        format!("🆕 Nouvelle issue sur {repo}")
    };

    let mut text = format!("{header}\n\n#{} {}\npar @{}", issue.number, issue.title, issue.user.login);
    if !issue.labels.is_empty() {
        let labels: Vec<&str> = issue.labels.iter().map(|label| label.name.as_str()).collect();
        text.push_str(&format!("\n🏷 {}", labels.join(", ")));
    }
    text.push_str(&format!("\n{}", issue.html_url));
    text
}

/// -------------------
/// TEST
/// -------------------
#[cfg(test)]
mod tests {
    use super::*;

    /// Fabrique une issue comme GitHub la renverrait.
    fn issue(number: u64, author: &str, kind: &str, labels: &[&str], is_pr: bool) -> Issue {
        let labels: Vec<_> = labels.iter().map(|name| serde_json::json!({ "name": name })).collect();
        let mut json = serde_json::json!({
            "number": number,
            "title": format!("Issue {number}"),
            "html_url": format!("https://github.com/moi/projet/issues/{number}"),
            "user": { "login": author, "type": kind },
            "labels": labels,
        });
        if is_pr {
            json["pull_request"] = serde_json::json!({ "url": "..." });
        }
        serde_json::from_value(json).unwrap()
    }

    fn numbers(issues: &[Issue]) -> Vec<u64> {
        issues.iter().map(|issue| issue.number).collect()
    }

    #[test]
    fn first_check_only_remembers() {
        let issues = vec![issue(5, "alice", "User", &[], false), issue(3, "bob", "User", &[], false)];
        let (fresh, newest) = new_issues(issues, None, "moi");
        assert!(fresh.is_empty());
        assert_eq!(newest, 5);
    }

    #[test]
    fn keeps_only_new_issues_from_other_people() {
        let issues = vec![
            issue(9, "alice", "User", &[], false),            // gardée
            issue(8, "Moi", "User", &[], false),              // c'est moi
            issue(7, "dependabot[bot]", "Bot", &[], false),   // un bot
            issue(6, "bob", "User", &[], true),               // une pull request
            issue(5, "carol", "User", &[], false),            // gardée
            issue(4, "dave", "User", &[], false),             // déjà vue
        ];
        let (fresh, newest) = new_issues(issues, Some(4), "moi");
        assert_eq!(numbers(&fresh), vec![5, 9]);
        assert_eq!(newest, 9);
    }

    #[test]
    fn never_goes_backwards() {
        // Si des issues ont été supprimées, on ne redescend pas.
        let (fresh, newest) = new_issues(vec![issue(3, "alice", "User", &[], false)], Some(10), "moi");
        assert!(fresh.is_empty());
        assert_eq!(newest, 10);
    }

    #[test]
    fn spots_bug_reports() {
        assert!(is_bug(&issue(1, "alice", "User", &["Bug"], false)));
        assert!(is_bug(&issue(1, "alice", "User", &["type: bug"], false)));
        assert!(!is_bug(&issue(1, "alice", "User", &["enhancement"], false)));

        let mut crash = issue(1, "alice", "User", &[], false);
        crash.title = "Crash au démarrage".to_string();
        assert!(is_bug(&crash));
    }

    #[test]
    fn formats_message() {
        let text = format_issue("moi/projet", &issue(12, "alice", "User", &["bug", "help wanted"], false));
        assert_eq!(
            text,
            "🐛 Rapport de bug sur moi/projet\n\n#12 Issue 12\npar @alice\n🏷 bug, help wanted\nhttps://github.com/moi/projet/issues/12"
        );
    }
}
