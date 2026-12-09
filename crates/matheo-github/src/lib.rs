//! Repère les nouvelles issues ouvertes par d'autres personnes sur tous tes dépôts GitHub.
//!
//! Pas besoin de lister les dépôts : une seule recherche GitHub (`user:ton-pseudo`)
//! couvre tous ceux qui t'appartiennent, y compris ceux que tu créeras plus tard.
//!
//! Cette crate ne connaît pas Telegram : elle renvoie seulement des textes prêts à envoyer.
//! C'est le planificateur (`matheo-scheduler`) qui décide quand vérifier et où envoyer.
//!
//! Les textes envoyés sont dans `messages.toml`, à la racine de cette crate.
//!
//! Les issues déjà vues sont enregistrées dans un fichier : après un redémarrage,
//! celles ouvertes pendant que le bot était éteint sont quand même envoyées.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use anyhow::Context;
use chrono::{Duration, Utc};
use matheo_messages::fill;
use serde::Deserialize;

/// Les textes des notifications, lus depuis `messages.toml` (à la racine de cette crate).
#[derive(Deserialize)]
struct Messages {
    bug_header: String,
    issue_header: String,
    issue: String,
    labels: String,
    labels_separator: String,
}

static MESSAGES: LazyLock<Messages> =
    LazyLock::new(|| matheo_messages::load("matheo-github", include_str!("../messages.toml")));

/// Vérifie que `messages.toml` est valide. À appeler au démarrage : le bot s'arrête
/// tout de suite avec une erreur claire plutôt qu'au premier message.
pub fn check_messages() {
    LazyLock::force(&MESSAGES);
}

/// Combien de jours en arrière on cherche. On repasse volontairement sur des issues
/// déjà vues : la recherche GitHub met parfois une minute à voir une nouvelle issue,
/// et sans ce chevauchement elle pourrait passer entre deux vérifications.
/// C'est aussi la durée maximale pendant laquelle le bot peut être éteint sans rien rater.
const FENETRE_JOURS: i64 = 7;

/// Ce qu'il faut pour surveiller GitHub, lu depuis le `.env`.
pub struct Settings {
    /// Ton pseudo GitHub : on surveille tes dépôts et on ignore tes propres issues.
    pub username: String,
    /// Token GitHub (facultatif) : nécessaire pour voir les dépôts privés.
    pub token: Option<String>,
    /// Le fichier où sont enregistrées les issues déjà vues.
    pub state_file: PathBuf,
}

/// Surveille tes dépôts et se souvient des issues déjà vues.
#[derive(Clone)]
pub struct GithubWatcher {
    client: reqwest::Client,
    settings: Arc<Settings>,
    /// Les identifiants des issues déjà vues. `None` tant qu'on n'a jamais vérifié
    /// (ni maintenant, ni lors d'un lancement précédent).
    seen: Arc<Mutex<Option<HashSet<u64>>>>,
}

/// La réponse de l'API de recherche.
#[derive(Deserialize)]
struct SearchResult {
    items: Vec<Issue>,
}

/// Une issue telle que l'API GitHub la renvoie (seulement les champs utiles).
#[derive(Deserialize)]
struct Issue {
    /// Identifiant unique sur tout GitHub (contrairement à `number`, unique par dépôt).
    id: u64,
    number: u64,
    title: String,
    html_url: String,
    /// Ex. "https://api.github.com/repos/moi/projet".
    repository_url: String,
    /// Ex. "2026-12-09T10:00:00Z".
    created_at: String,
    user: User,
    #[serde(default)]
    labels: Vec<Label>,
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
    /// Crée le surveillant, en reprenant les issues déjà vues lors du lancement précédent.
    pub fn new(settings: Settings) -> GithubWatcher {
        let seen = load_seen(&settings.state_file);
        GithubWatcher {
            client: reqwest::Client::new(),
            settings: Arc::new(settings),
            seen: Arc::new(Mutex::new(seen)),
        }
    }

    /// À appeler une fois avant de lancer la tâche : crée le fichier des issues vues s'il n'existe pas.
    ///
    /// Il est rempli avec les issues déjà présentes sur GitHub, sans les envoyer :
    /// seules celles ouvertes ensuite seront notifiées. Si le fichier existe déjà, rien ne change.
    /// Échoue si GitHub est injoignable ou si le fichier ne peut pas être écrit (dossier
    /// en lecture seule, par exemple) : mieux vaut le savoir dès le démarrage.
    ///
    /// Renvoie `Some(nombre d'issues mémorisées)` si le fichier vient d'être créé,
    /// `None` s'il existait déjà.
    pub async fn init(&self) -> anyhow::Result<Option<usize>> {
        let path = &self.settings.state_file;
        if path.exists() {
            log::info!("{} trouvé : reprise des issues déjà vues", path.display());
            return Ok(None);
        }

        // Crée le dossier parent s'il manque (ex. "data/github_seen.json").
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).with_context(|| format!("création du dossier {}", dir.display()))?;
        }

        let issues = self.search_issues().await.context("lecture des issues existantes sur GitHub")?;
        let seen: HashSet<u64> = issues.iter().map(|issue| issue.id).collect();
        save_seen(path, &seen).with_context(|| format!("création de {}", path.display()))?;
        let count = seen.len();
        log::info!("{} créé : {count} issue(s) existante(s) mémorisée(s)", path.display());
        *self.seen.lock().unwrap() = Some(seen);
        Ok(Some(count))
    }

    /// Cherche les nouvelles issues et renvoie un message pour chacune.
    ///
    /// La toute première fois (pas encore de fichier), on retient seulement les issues
    /// existantes sans rien renvoyer : sinon tu recevrais celles des derniers jours.
    pub async fn check(&self) -> Vec<String> {
        let issues = match self.search_issues().await {
            Ok(issues) => issues,
            Err(error) => {
                log::error!("Recherche des issues GitHub impossible : {error:#}");
                return Vec::new();
            }
        };

        let mut seen = self.seen.lock().unwrap();
        let (fresh, now_seen) = new_issues(issues, seen.as_ref(), &self.settings.username);
        if let Err(error) = save_seen(&self.settings.state_file, &now_seen) {
            log::error!("Impossible d'enregistrer {} : {error:#}", self.settings.state_file.display());
        }
        *seen = Some(now_seen);
        fresh.iter().map(format_issue).collect()
    }

    /// Demande à GitHub les issues récentes ouvertes par d'autres sur tes dépôts.
    async fn search_issues(&self) -> anyhow::Result<Vec<Issue>> {
        let me = &self.settings.username;
        let since = (Utc::now() - Duration::days(FENETRE_JOURS)).format("%Y-%m-%d");
        // is:issue = pas les pull requests ; -author:moi = pas mes propres issues.
        let query = format!("user:{me} is:issue -author:{me} created:>={since}");

        let mut request = self
            .client
            .get("https://api.github.com/search/issues")
            .query(&[("q", query.as_str()), ("sort", "created"), ("order", "desc"), ("per_page", "100")])
            .header("User-Agent", "matheo-bot") // GitHub refuse les requêtes sans User-Agent.
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(token) = &self.settings.token {
            request = request.bearer_auth(token);
        }

        let result: SearchResult = request.send().await?.error_for_status()?.json().await?;
        Ok(result.items)
    }
}

/// Relit les issues déjà vues. `None` si le fichier n'existe pas (premier lancement) ou est illisible.
fn load_seen(path: &Path) -> Option<HashSet<u64>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return None,
        Err(error) => {
            log::warn!("Lecture de {} impossible, on repart de zéro : {error}", path.display());
            return None;
        }
    };
    match serde_json::from_str(&text) {
        Ok(seen) => Some(seen),
        Err(error) => {
            log::warn!("{} est abîmé, on repart de zéro : {error}", path.display());
            None
        }
    }
}

/// Enregistre les issues déjà vues, sous la forme d'une liste JSON : `[12, 34, 56]`.
fn save_seen(path: &Path, seen: &HashSet<u64>) -> anyhow::Result<()> {
    let mut ids: Vec<u64> = seen.iter().copied().collect();
    ids.sort(); // Pour un fichier lisible et stable d'une fois sur l'autre.
    std::fs::write(path, serde_json::to_string(&ids)?)?;
    Ok(())
}

/// Garde les issues pas encore vues, ouvertes par une personne (ni toi, ni un bot).
/// Renvoie aussi les identifiants à retenir pour la prochaine fois.
fn new_issues(issues: Vec<Issue>, seen: Option<&HashSet<u64>>, me: &str) -> (Vec<Issue>, HashSet<u64>) {
    // On ne garde que les identifiants de cette recherche : les plus anciennes sont
    // sorties de la fenêtre et ne reviendront plus, inutile de s'en souvenir.
    let now_seen: HashSet<u64> = issues.iter().map(|issue| issue.id).collect();

    // Premier passage : on se contente de mémoriser.
    let Some(seen) = seen else {
        return (Vec::new(), now_seen);
    };

    let mut fresh: Vec<Issue> = issues
        .into_iter()
        .filter(|issue| !seen.contains(&issue.id))
        .filter(|issue| !issue.user.login.eq_ignore_ascii_case(me))
        .filter(|issue| issue.user.kind != "Bot")
        .collect();
    // De la plus ancienne à la plus récente (les dates ISO se trient comme du texte).
    fresh.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    (fresh, now_seen)
}

/// "https://api.github.com/repos/moi/projet" -> "moi/projet"
fn repo_name(issue: &Issue) -> &str {
    issue
        .repository_url
        .strip_prefix("https://api.github.com/repos/")
        .unwrap_or(&issue.repository_url)
}

/// Une issue ressemble-t-elle à un rapport de bug ?
fn is_bug(issue: &Issue) -> bool {
    let title = issue.title.to_lowercase();
    issue.labels.iter().any(|label| label.name.to_lowercase().contains("bug"))
        || ["bug", "crash"].iter().any(|word| title.contains(word))
}

/// Construit le texte envoyé sur Telegram, à partir de `messages.toml`.
fn format_issue(issue: &Issue) -> String {
    let repo = repo_name(issue);
    let header = if is_bug(issue) { &MESSAGES.bug_header } else { &MESSAGES.issue_header };

    let labels = if issue.labels.is_empty() {
        String::new()
    } else {
        let names: Vec<&str> = issue.labels.iter().map(|label| label.name.as_str()).collect();
        fill(&MESSAGES.labels, &[("labels", &names.join(&MESSAGES.labels_separator))])
    };

    fill(
        &MESSAGES.issue,
        &[
            ("header", &fill(header, &[("repo", &repo)])),
            ("number", &issue.number),
            ("title", &issue.title),
            ("author", &issue.user.login),
            ("labels", &labels),
            ("url", &issue.html_url),
        ],
    )
}

/// -------------------
/// TEST
/// -------------------
#[cfg(test)]
mod tests {
    use super::*;

    /// Fabrique une issue comme la recherche GitHub la renverrait.
    fn issue(id: u64, author: &str, kind: &str, labels: &[&str]) -> Issue {
        let labels: Vec<_> = labels.iter().map(|name| serde_json::json!({ "name": name })).collect();
        serde_json::from_value(serde_json::json!({
            "id": id,
            "number": id + 100,
            "title": format!("Issue {id}"),
            "html_url": format!("https://github.com/moi/projet/issues/{}", id + 100),
            "repository_url": "https://api.github.com/repos/moi/projet",
            "created_at": format!("2026-12-09T10:00:{id:02}Z"),
            "user": { "login": author, "type": kind },
            "labels": labels,
        }))
        .unwrap()
    }

    fn ids(issues: &[Issue]) -> Vec<u64> {
        issues.iter().map(|issue| issue.id).collect()
    }

    #[test]
    fn first_check_only_remembers() {
        let issues = vec![issue(2, "alice", "User", &[]), issue(1, "bob", "User", &[])];
        let (fresh, seen) = new_issues(issues, None, "moi");
        assert!(fresh.is_empty());
        assert_eq!(seen, HashSet::from([1, 2]));
    }

    #[test]
    fn keeps_only_unseen_issues_from_people() {
        let issues = vec![
            issue(6, "alice", "User", &[]),           // gardée
            issue(5, "Moi", "User", &[]),             // c'est moi
            issue(4, "dependabot[bot]", "Bot", &[]),  // un bot
            issue(3, "carol", "User", &[]),           // gardée
            issue(2, "dave", "User", &[]),            // déjà vue
        ];
        let already_seen = HashSet::from([1, 2]);
        let (fresh, seen) = new_issues(issues, Some(&already_seen), "moi");
        assert_eq!(ids(&fresh), vec![3, 6]); // De la plus ancienne à la plus récente.
        assert_eq!(seen, HashSet::from([2, 3, 4, 5, 6])); // La 1 est sortie de la fenêtre.
    }

    #[test]
    fn spots_bug_reports() {
        assert!(is_bug(&issue(1, "alice", "User", &["Bug"])));
        assert!(is_bug(&issue(1, "alice", "User", &["type: bug"])));
        assert!(!is_bug(&issue(1, "alice", "User", &["enhancement"])));

        let mut crash = issue(1, "alice", "User", &[]);
        crash.title = "Crash au démarrage".to_string();
        assert!(is_bug(&crash));
    }

    #[test]
    fn formats_message() {
        // On vérifie le contenu, pas la formulation : messages.toml peut changer sans casser ce test.
        let bug = format_issue(&issue(12, "alice", "User", &["bug", "help wanted"]));
        for part in [
            fill(&MESSAGES.bug_header, &[("repo", &"moi/projet")]).as_str(),
            "112",
            "Issue 12",
            "alice",
            "help wanted",
            "https://github.com/moi/projet/issues/112",
        ] {
            assert!(bug.contains(part), "« {part} » absent de :\n{bug}");
        }

        let other = format_issue(&issue(13, "bob", "User", &[]));
        assert!(other.contains(&fill(&MESSAGES.issue_header, &[("repo", &"moi/projet")])));
    }
}
