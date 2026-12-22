mod config;

use std::sync::LazyLock;

use matheo_github::GithubWatcher;
use matheo_messages::fill;
use matheo_modrinth::{ModrinthStats, ModrinthWatcher};
use matheo_telegram::MessageManager;
use serde::Deserialize;

/// Les textes du programme principal, lus depuis `messages.toml` (à la racine de cette crate).
#[derive(Deserialize)]
struct Messages {
    online: String,
}

static MESSAGES: LazyLock<Messages> =
    LazyLock::new(|| matheo_messages::load("matheo", include_str!("../messages.toml")));

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Affiche les logs de niveau "info" et plus graves dans le terminal.
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    // Vérifie tous les messages.toml dès le départ : en cas de faute de frappe,
    // le bot s'arrête ici avec une erreur claire au lieu de planter plus tard.
    LazyLock::force(&MESSAGES);
    matheo_telegram::check_messages();
    matheo_api::check_messages();
    matheo_scheduler::check_messages();
    matheo_github::check_messages();
    matheo_modrinth::check_messages();

    let config = config::Config::from_env()?;
    let message_manager = MessageManager::new(config.telegram_token, config.chat_id);

    let message = fill(&MESSAGES.online, &[("version", &env!("CARGO_PKG_VERSION"))]);

    // -------------------------
    // Action de démarrage
    // -------------------------
    message_manager.send(&message).await?;
    log::info!("{}", &message);
    matheo_api::start(config.api_addr, message_manager.clone(), config.api_key).await?;
    let github = config.github.map(|settings| {
        log::info!("Surveillance des dépôts GitHub de {}", settings.username);
        GithubWatcher::new(settings)
    });
    let modrinth = config.modrinth.map(|settings| {
        log::info!("Bilan Modrinth quotidien activé (09:00)");
        ModrinthStats::new(settings)
    });
    let modrinth_watcher = config.modrinth_watcher.map(|settings| {
        log::info!("Suivi de la validation des projets Modrinth de {}", settings.username);
        ModrinthWatcher::new(settings)
    });
    let _scheduler =
        matheo_scheduler::start(message_manager.clone(), github, modrinth.clone(), modrinth_watcher).await?;
    message_manager.listen_for_commands(modrinth).await;
    // -------------------------
    Ok(())
}

/// -------------------
/// TEST
/// -------------------
#[cfg(test)]
mod tests {
    #[test]
    fn messages_file_is_valid() {
        std::sync::LazyLock::force(&super::MESSAGES);
    }
}
