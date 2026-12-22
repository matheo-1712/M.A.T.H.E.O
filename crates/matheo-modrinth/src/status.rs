//! Repère quand les modérateurs de Modrinth valident, refusent ou retiennent un de tes projets.
//!
//! Le dernier statut connu de chaque projet est enregistré dans un fichier : une décision prise
//! pendant que le bot était éteint est quand même annoncée au redémarrage.
//!
//! Le token a besoin des droits « Read projects » et « Read organizations » (pour les projets
//! qui appartiennent à une organisation). Attention : sans eux, Modrinth ne renvoie pas
//! d'erreur, il cache simplement les projets qui ne sont pas publics.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Context;
use chrono::{DateTime, Duration, Utc};
use matheo_messages::fill;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::MESSAGES;

/// Un projet jamais vu n'est annoncé que si la décision est récente : sinon, rejoindre une équipe
/// ou ajouter un droit au token annoncerait de vieilles décisions.
const RECENT_JOURS: i64 = 7;

/// Ce qu'il faut pour suivre la validation de tes projets, lu depuis le `.env`.
pub struct WatcherSettings {
    /// Token personnel Modrinth, avec les droits « Read projects » et « Read organizations ».
    pub token: String,
    /// Ton pseudo Modrinth.
    pub username: String,
    /// Le fichier où est enregistré le dernier statut connu de chaque projet.
    pub state_file: PathBuf,
}

/// Le dernier statut connu de chaque projet, rangé par identifiant.
type KnownProjects = BTreeMap<String, String>;

/// Suit le statut de tes projets Modrinth.
#[derive(Clone)]
pub struct ModrinthWatcher {
    client: reqwest::Client,
    settings: Arc<WatcherSettings>,
    /// `None` tant qu'on n'a jamais vérifié (ni maintenant, ni lors d'un lancement précédent).
    known: Arc<Mutex<Option<KnownProjects>>>,
}

/// Ce que `init` a trouvé au tout premier lancement.
#[derive(Debug, PartialEq)]
pub struct InitSummary {
    /// Nombre de projets suivis.
    pub count: usize,
    /// Parmi eux, ceux en attente de validation.
    pub pending: usize,
}

/// Une décision à annoncer. Une fois `text` envoyé, passe-la à [`ModrinthWatcher::confirm`].
pub struct StatusChange {
    pub text: String,
    id: String,
    status: String,
}

/// Un projet tel que l'API Modrinth le renvoie (seulement les champs utiles).
#[derive(Deserialize)]
struct UserProject {
    id: String,
    name: String,
    slug: Option<String>,
    /// "draft", "processing" (en attente), "approved", "unlisted", "private", "rejected" ou "withheld".
    status: String,
    /// Date d'envoi aux modérateurs.
    queued: Option<DateTime<Utc>>,
    /// Date de la première validation.
    approved: Option<DateTime<Utc>>,
}

/// Une organisation dont tu es membre.
#[derive(Deserialize)]
struct Organization {
    id: String,
}

/// La décision des modérateurs.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Verdict {
    Approved,
    Rejected,
    Withheld,
}

impl Verdict {
    /// `None` si aucune décision n'est prise (brouillon, en attente, statut inconnu).
    fn from_status(status: &str) -> Option<Verdict> {
        match status {
            // Une fois validé, un projet peut être public, non répertorié ou privé, au choix de l'auteur.
            "approved" | "unlisted" | "private" => Some(Verdict::Approved),
            "rejected" => Some(Verdict::Rejected),
            "withheld" => Some(Verdict::Withheld),
            _ => None,
        }
    }
}

impl ModrinthWatcher {
    /// Crée le suivi, en reprenant les statuts connus lors du lancement précédent.
    pub fn new(settings: WatcherSettings) -> ModrinthWatcher {
        let known = load_known(&settings.state_file);
        ModrinthWatcher {
            client: reqwest::Client::new(),
            settings: Arc::new(settings),
            known: Arc::new(Mutex::new(known)),
        }
    }

    /// À appeler une fois avant de lancer la tâche : mémorise le statut actuel de tes projets
    /// sans rien annoncer. Renvoie `None` si le fichier existait déjà : rien ne change alors.
    pub async fn init(&self) -> anyhow::Result<Option<InitSummary>> {
        let path = &self.settings.state_file;
        if path.exists() {
            log::info!("{} trouvé : reprise des statuts déjà connus", path.display());
            return Ok(None);
        }
        let projects = self.fetch_projects().await?;
        let summary = InitSummary {
            count: projects.len(),
            pending: projects.iter().filter(|project| project.status == "processing").count(),
        };
        let known = remember_all(&projects);
        save_known(path, &known).with_context(|| format!("création de {}", path.display()))?;
        log::info!("{} créé : {summary:?}", path.display());
        *self.known.lock().unwrap() = Some(known);
        Ok(Some(summary))
    }

    /// Cherche les décisions prises depuis la dernière vérification.
    ///
    /// Une décision est renvoyée à chaque appel tant qu'elle n'a pas été confirmée :
    /// si Telegram est injoignable, elle sera donc renvoyée la fois suivante.
    pub async fn check(&self) -> Vec<StatusChange> {
        let projects = match self.fetch_projects().await {
            Ok(projects) => projects,
            Err(error) => {
                log::error!("Lecture des projets Modrinth impossible : {error:#}");
                return Vec::new();
            }
        };
        let mut guard = self.known.lock().unwrap();
        let changes = match guard.as_mut() {
            Some(known) => find_changes(&projects, known, Utc::now()),
            // Toute première vérification : on se contente de mémoriser.
            None => {
                *guard = Some(remember_all(&projects));
                Vec::new()
            }
        };
        self.save(guard.as_ref());
        changes
    }

    /// Retient qu'une décision a bien été annoncée : elle ne le sera plus.
    pub fn confirm(&self, change: StatusChange) {
        let mut guard = self.known.lock().unwrap();
        guard.get_or_insert_default().insert(change.id, change.status);
        self.save(guard.as_ref());
    }

    fn save(&self, known: Option<&KnownProjects>) {
        let path = &self.settings.state_file;
        if let Some(known) = known
            && let Err(error) = save_known(path, known)
        {
            log::error!("Impossible d'enregistrer {} : {error:#}", path.display());
        }
    }

    /// Demande à Modrinth tous tes projets : les tiens et ceux de tes organisations,
    /// y compris ceux en attente si le token le permet.
    async fn fetch_projects(&self) -> anyhow::Result<Vec<UserProject>> {
        let username = &self.settings.username;
        let Some(mut projects) = self.get::<Vec<UserProject>>(&format!("user/{username}/projects")).await? else {
            anyhow::bail!("utilisateur Modrinth « {username} » introuvable, vérifie MODRINTH_USERNAME");
        };
        // Les projets d'une organisation ne figurent pas dans la liste ci-dessus.
        let organizations: Vec<Organization> =
            self.get(&format!("user/{username}/organizations")).await?.unwrap_or_default();
        for organization in organizations {
            let path = format!("organization/{}/projects", organization.id);
            projects.extend(self.get::<Vec<UserProject>>(&path).await?.unwrap_or_default());
        }
        // Un projet peut apparaître deux fois : par l'organisation et par sa propre équipe.
        projects.sort_by(|a, b| a.id.cmp(&b.id));
        projects.dedup_by(|a, b| a.id == b.id);
        Ok(projects)
    }

    /// Lit une adresse de l'API Modrinth. `None` si elle n'existe pas (404).
    async fn get<T: DeserializeOwned>(&self, path: &str) -> anyhow::Result<Option<T>> {
        let response = self
            .client
            .get(format!("https://api.modrinth.com/v3/{path}"))
            .header("User-Agent", "matheo-bot")
            .header("Authorization", &self.settings.token)
            .send()
            .await?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        Ok(Some(response.error_for_status()?.json().await?))
    }
}

/// Le statut de chaque projet, tel quel.
fn remember_all(projects: &[UserProject]) -> KnownProjects {
    projects.iter().map(|project| (project.id.clone(), project.status.clone())).collect()
}

/// Compare les projets à ce qu'on savait. Les changements sans décision (brouillon envoyé
/// aux modérateurs, par exemple) sont retenus tout de suite ; les autres attendent `confirm`.
/// Un projet absent de la réponse n'est pas oublié : il peut y revenir à la vérification suivante.
fn find_changes(projects: &[UserProject], known: &mut KnownProjects, now: DateTime<Utc>) -> Vec<StatusChange> {
    let mut changes = Vec::new();
    for project in projects {
        let old = known.get(&project.id).map(String::as_str);
        match new_verdict(project, old, now) {
            Some(verdict) => changes.push(StatusChange {
                text: format_change(project, verdict, now),
                id: project.id.clone(),
                status: project.status.clone(),
            }),
            None => {
                known.insert(project.id.clone(), project.status.clone());
            }
        }
    }
    changes
}

/// La décision à annoncer pour ce projet, s'il y en a une nouvelle.
fn new_verdict(project: &UserProject, old: Option<&str>, now: DateTime<Utc>) -> Option<Verdict> {
    let verdict = Verdict::from_status(&project.status)?;
    let is_new = match old {
        Some(old) => Verdict::from_status(old) != Some(verdict),
        None => {
            let date = if verdict == Verdict::Approved { project.approved } else { project.queued };
            date.is_some_and(|date| now - date < Duration::days(RECENT_JOURS))
        }
    };
    is_new.then_some(verdict)
}

/// Construit le texte envoyé sur Telegram, à partir de `messages.toml`.
fn format_change(project: &UserProject, verdict: Verdict, now: DateTime<Utc>) -> String {
    let m = &*MESSAGES;
    let template = match verdict {
        Verdict::Approved => &m.status_approved,
        Verdict::Rejected => &m.status_rejected,
        Verdict::Withheld => &m.status_withheld,
    };
    let delay = match project.queued {
        Some(queued) => {
            // `approved` est la date de la première validation : elle ne compte que si elle suit cet envoi.
            let decided = project.approved.filter(|date| *date >= queued).unwrap_or(now);
            fill(&m.status_delay, &[("duration", &format_duration(decided - queued))])
        }
        None => String::new(),
    };
    let slug = project.slug.as_ref().unwrap_or(&project.id);
    fill(
        template,
        &[
            ("delay", &delay),
            ("url", &format!("https://modrinth.com/project/{slug}")),
            ("name", &project.name),
        ],
    )
}

/// "2 j" à partir de 48 heures, "5 h" en dessous (au moins "1 h").
fn format_duration(duration: Duration) -> String {
    if duration.num_hours() >= 48 {
        fill(&MESSAGES.duration_days, &[("count", &duration.num_days())])
    } else {
        fill(&MESSAGES.duration_hours, &[("count", &duration.num_hours().max(1))])
    }
}

/// Relit les statuts connus. `None` si le fichier n'existe pas (premier lancement) ou est illisible.
fn load_known(path: &Path) -> Option<KnownProjects> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return None,
        Err(error) => {
            log::warn!("Lecture de {} impossible, on repart de zéro : {error}", path.display());
            return None;
        }
    };
    match serde_json::from_str(&text) {
        Ok(known) => Some(known),
        Err(error) => {
            log::warn!("{} est abîmé, on repart de zéro : {error}", path.display());
            None
        }
    }
}

fn save_known(path: &Path, known: &KnownProjects) -> anyhow::Result<()> {
    std::fs::write(path, serde_json::to_string_pretty(known)?)?;
    Ok(())
}

/// -------------------
/// TEST
/// -------------------
#[cfg(test)]
mod tests {
    use super::*;

    fn date(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    fn now() -> DateTime<Utc> {
        date("2026-12-22T12:00:00Z")
    }

    /// Un projet comme l'API le renverrait, envoyé aux modérateurs il y a 3 jours.
    fn project(id: &str, status: &str) -> UserProject {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": format!("Projet {id}"),
            "slug": format!("projet-{id}"),
            "status": status,
            "queued": "2026-12-19T12:00:00Z",
            "approved": null,
            "downloads": 12,
        }))
        .unwrap()
    }

    /// Les textes annoncés quand un projet passe du statut `old` au statut `new`.
    fn change(old: &str, new: &str) -> Vec<String> {
        let mut known = remember_all(&[project("A", old)]);
        find_changes(&[project("A", new)], &mut known, now()).into_iter().map(|change| change.text).collect()
    }

    #[test]
    fn announces_decisions() {
        for new in ["approved", "unlisted", "private", "rejected", "withheld"] {
            let texts = change("processing", new);
            assert_eq!(texts.len(), 1, "processing -> {new}");
            assert!(texts[0].contains("Projet A") && texts[0].contains("https://modrinth.com/project/projet-A"));
        }
        assert_ne!(change("processing", "approved"), change("processing", "rejected"));
        assert_eq!(change("rejected", "approved").len(), 1);
        assert_eq!(change("approved", "withheld").len(), 1);
    }

    #[test]
    fn stays_quiet_without_a_new_decision() {
        for (old, new) in [
            ("draft", "processing"),
            ("processing", "draft"),
            ("processing", "processing"),
            ("rejected", "processing"),
            ("rejected", "rejected"),
            ("approved", "unlisted"), // Simple changement de visibilité par l'auteur.
            ("private", "approved"),
        ] {
            assert!(change(old, new).is_empty(), "{old} -> {new}");
        }
    }

    #[test]
    fn repeats_until_confirmed() {
        let file = std::env::temp_dir().join(format!("matheo_modrinth_status_{}.json", std::process::id()));
        let watcher = ModrinthWatcher::new(WatcherSettings {
            token: "faux".to_string(),
            username: "moi".to_string(),
            state_file: file.clone(),
        });
        *watcher.known.lock().unwrap() = Some(remember_all(&[project("A", "processing")]));
        let approved = [project("A", "approved")];
        let find = || find_changes(&approved, watcher.known.lock().unwrap().as_mut().unwrap(), now());

        assert_eq!(find().len(), 1);
        let mut again = find();
        assert_eq!(again.len(), 1, "envoi raté : la décision doit revenir");
        watcher.confirm(again.remove(0));
        assert!(find().is_empty(), "une fois confirmée, elle ne revient plus");

        // Et c'est toujours vrai après un redémarrage.
        let reloaded = load_known(&file);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(reloaded, *watcher.known.lock().unwrap());
    }

    #[test]
    fn unknown_projects_are_announced_only_if_recent() {
        let mut recent = project("A", "approved");
        recent.approved = Some(date("2026-12-21T12:00:00Z"));
        let mut old = project("B", "approved");
        old.approved = Some(date("2025-01-01T12:00:00Z"));
        let mut old_rejected = project("C", "rejected");
        old_rejected.queued = None;

        let mut known = KnownProjects::new();
        let changes = find_changes(&[recent, old, old_rejected], &mut known, now());
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].id, "A");
        assert!(known.contains_key("B") && known.contains_key("C"));
    }

    #[test]
    fn missing_projects_are_not_forgotten() {
        let mut known = remember_all(&[project("A", "processing")]);
        assert!(find_changes(&[], &mut known, now()).is_empty());
        assert_eq!(find_changes(&[project("A", "approved")], &mut known, now()).len(), 1);
    }

    #[test]
    fn computes_the_waiting_time() {
        let text = |project: &UserProject| format_change(project, Verdict::Approved, now());
        let three_days = format_duration(Duration::days(3));
        let mut approved = project("A", "approved");
        assert!(text(&approved).contains(&three_days));

        // La date de validation compte si elle suit l'envoi...
        approved.approved = Some(date("2026-12-19T17:00:00Z"));
        assert!(text(&approved).contains(&format_duration(Duration::hours(5))));
        // ... mais pas si c'est celle d'une validation précédente.
        approved.approved = Some(date("2025-01-01T12:00:00Z"));
        assert!(text(&approved).contains(&three_days));

        assert_eq!(format_duration(Duration::hours(47)), fill(&MESSAGES.duration_hours, &[("count", &47)]));
        assert_eq!(format_duration(Duration::minutes(5)), fill(&MESSAGES.duration_hours, &[("count", &1)]));
    }
}
