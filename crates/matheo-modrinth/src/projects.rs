//! La liste de tous tes projets Modrinth : les tiens et ceux de tes organisations.
//!
//! Le token a besoin des droits « Read projects » et « Read organizations ». Attention : sans eux,
//! Modrinth ne renvoie pas d'erreur, il cache simplement les projets qui ne sont pas publics.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde::de::DeserializeOwned;

/// Un projet tel que l'API Modrinth le renvoie (seulement les champs utiles).
#[derive(Deserialize)]
pub(crate) struct UserProject {
    pub id: String,
    pub name: String,
    pub slug: Option<String>,
    /// "draft", "processing" (en attente), "approved", "unlisted", "private", "rejected" ou "withheld".
    pub status: String,
    /// L'identifiant de l'organisation à qui appartient le projet, s'il y en a une.
    pub organization: Option<String>,
    /// Date de création du projet.
    pub published: DateTime<Utc>,
    /// Date d'envoi aux modérateurs.
    pub queued: Option<DateTime<Utc>>,
    /// Date de la première validation.
    pub approved: Option<DateTime<Utc>>,
}

/// Une organisation dont tu es membre.
#[derive(Deserialize)]
pub(crate) struct Organization {
    pub id: String,
    pub name: String,
}

/// Tous tes projets, et les organisations dont tu es membre.
pub(crate) struct Portfolio {
    pub projects: Vec<UserProject>,
    pub organizations: Vec<Organization>,
}

/// Demande à Modrinth tous les projets de `username` et de ses organisations,
/// y compris ceux en attente si le token le permet.
pub(crate) async fn fetch_portfolio(
    client: &reqwest::Client,
    token: &str,
    username: &str,
) -> anyhow::Result<Portfolio> {
    let path = format!("user/{username}/projects");
    let Some(mut projects) = get::<Vec<UserProject>>(client, token, &path).await? else {
        anyhow::bail!("utilisateur Modrinth « {username} » introuvable, vérifie MODRINTH_USERNAME");
    };
    // Un projet d'organisation ne figure dans la liste ci-dessus que si tu es aussi dans sa propre équipe.
    let organizations: Vec<Organization> =
        get(client, token, &format!("user/{username}/organizations")).await?.unwrap_or_default();
    for organization in &organizations {
        let path = format!("organization/{}/projects", organization.id);
        projects.extend(get::<Vec<UserProject>>(client, token, &path).await?.unwrap_or_default());
    }
    // Un projet peut apparaître deux fois : par l'organisation et par sa propre équipe.
    projects.sort_by(|a, b| a.id.cmp(&b.id));
    projects.dedup_by(|a, b| a.id == b.id);
    Ok(Portfolio { projects, organizations })
}

/// Lit une adresse de l'API Modrinth. `None` si elle n'existe pas (404).
pub(crate) async fn get<T: DeserializeOwned>(
    client: &reqwest::Client,
    token: &str,
    path: &str,
) -> anyhow::Result<Option<T>> {
    let response = client
        .get(format!("https://api.modrinth.com/v3/{path}"))
        .header("User-Agent", "matheo-bot") // Modrinth demande un User-Agent qui identifie le programme.
        .header("Authorization", token) // Modrinth attend le token seul, sans "Bearer".
        .send()
        .await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    Ok(Some(response.error_for_status()?.json().await?))
}
