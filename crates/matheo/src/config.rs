use anyhow::Context;
use matheo_github::Settings as GithubSettings;
use matheo_modrinth::{DEFAULT_TOP_PROJECTS, Settings as ModrinthSettings, WatcherSettings};
use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;

/// Toute la configuration de l'assistant, lue depuis le fichier `.env`.
pub struct Config {
    pub telegram_token: String,
    pub chat_id: i64,
    pub api_addr: SocketAddr,
    pub api_key: String,
    /// `None` si GITHUB_USERNAME est vide : la surveillance GitHub est alors désactivée.
    pub github: Option<GithubSettings>,
    /// `None` si MODRINTH_TOKEN est vide : le bilan Modrinth est alors désactivé.
    pub modrinth: Option<ModrinthSettings>,
    /// `None` si MODRINTH_TOKEN ou MODRINTH_USERNAME est vide : l'alerte de validation est alors désactivée.
    pub modrinth_watcher: Option<WatcherSettings>,
}

impl Config {
    /// Lit le fichier `.env` puis construit la configuration.
    pub fn from_env() -> anyhow::Result<Config> {
        // Charge le fichier .env dans les variables d'environnement.
        // `.ok()` = "si le fichier n'existe pas, ce n'est pas grave".
        dotenvy::dotenv().ok();

        // =========================================
        // Chargement des variables d'environnement
        // =========================================
        let telegram_token =
            env::var("TELEGRAM_BOT_TOKEN").context("TELEGRAM_BOT_TOKEN manque dans .env")?;

        let chat_id = env::var("TELEGRAM_CHAT_ID")
            .context("TELEGRAM_CHAT_ID manque dans .env")?
            .parse()
            .context("TELEGRAM_CHAT_ID doit être un nombre")?;

        let api_addr = env::var("API_ADDR")
            .unwrap_or_else(|_| "127.0.0.1:3000".to_string())
            .parse()
            .context("API_ADDR doit ressembler à 127.0.0.1:3000")?;

        let api_key = env::var("API_KEY").context("API_KEY manque dans .env")?;

        let github = github_from_env()?;
        let modrinth = modrinth_from_env()?;
        let modrinth_watcher = modrinth_watcher_from_env();

        Ok(Config {
            telegram_token,
            chat_id,
            api_addr,
            api_key,
            github,
            modrinth,
            modrinth_watcher,
        })
    }
}

/// Lit la configuration GitHub. Sans GITHUB_USERNAME, la surveillance est désactivée.
fn github_from_env() -> anyhow::Result<Option<GithubSettings>> {
    let Some(username) = non_empty("GITHUB_USERNAME") else {
        return Ok(None);
    };
    let token = non_empty("GITHUB_TOKEN");

    Ok(Some(GithubSettings {
        username,
        token,
        // Créé au premier lancement dans le dossier courant (/data avec Docker).
        state_file: PathBuf::from("github_seen.json"),
    }))
}

/// Lit la configuration Modrinth. Sans MODRINTH_TOKEN, le bilan est désactivé.
fn modrinth_from_env() -> anyhow::Result<Option<ModrinthSettings>> {
    let Some(token) = non_empty("MODRINTH_TOKEN") else {
        return Ok(None);
    };
    let top_projects = match non_empty("MODRINTH_TOP_PROJECTS") {
        Some(value) => value.parse().context("MODRINTH_TOP_PROJECTS doit être un nombre")?,
        None => DEFAULT_TOP_PROJECTS,
    };
    Ok(Some(ModrinthSettings { token, username: non_empty("MODRINTH_USERNAME"), top_projects }))
}

/// Lit la configuration de l'alerte de validation Modrinth. Il faut le token et le pseudo.
fn modrinth_watcher_from_env() -> Option<WatcherSettings> {
    Some(WatcherSettings {
        token: non_empty("MODRINTH_TOKEN")?,
        username: non_empty("MODRINTH_USERNAME")?,
        // Créé au premier lancement dans le dossier courant (/data avec Docker).
        state_file: PathBuf::from("modrinth_status.json"),
    })
}

/// Lit une variable d'environnement. Une variable vide compte comme une variable absente.
fn non_empty(name: &str) -> Option<String> {
    env::var(name).ok().map(|value| value.trim().to_string()).filter(|value| !value.is_empty())
}
