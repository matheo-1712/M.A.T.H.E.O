//! Les tâches qui se lancent toutes seules, à heure fixe.

use chrono_tz::Europe::Paris;
use std::sync::LazyLock;

use matheo_github::GithubWatcher;
use matheo_messages::fill;
use matheo_modrinth::{ModrinthStats, ModrinthWatcher};
use matheo_telegram::MessageManager;
use serde::Deserialize;
use tokio_cron_scheduler::{Job, JobScheduler};

/// Les textes des tâches planifiées, lus depuis `messages.toml` (à la racine de cette crate).
#[derive(Deserialize)]
pub(crate) struct Messages {
    modrinth_error: String,
    github_init: String,
    github_init_error: String,
    modrinth_init: String,
    modrinth_init_error: String,
}

pub(crate) static MESSAGES: LazyLock<Messages> =
    LazyLock::new(|| matheo_messages::load("matheo-scheduler", include_str!("../messages.toml")));

/// Vérifie que `messages.toml` est valide. À appeler au démarrage : le bot s'arrête
/// tout de suite avec une erreur claire plutôt qu'au premier message.
pub fn check_messages() {
    LazyLock::force(&MESSAGES);
}

/// Crée le planificateur, y ajoute les tâches et le démarre.
///
/// `github`, `modrinth` et `modrinth_watcher` valent `None` s'ils ne sont pas configurés dans le `.env`.
pub async fn start(
    message_manager: MessageManager,
    github: Option<GithubWatcher>,
    modrinth: Option<ModrinthStats>,
    modrinth_watcher: Option<ModrinthWatcher>,
) -> anyhow::Result<JobScheduler> {
    let scheduler = JobScheduler::new().await?;
    if let Some(watcher) = github {
        // Initialisation : crée github_seen.json s'il n'existe pas encore.
        let announce = match watcher.init().await {
            Ok(None) => None, // Fichier déjà là : rien à signaler.
            Ok(Some(count)) => Some(fill(&MESSAGES.github_init, &[("count", &count)])),
            Err(error) => {
                log::error!("Initialisation GitHub impossible : {error:#}");
                Some(fill(&MESSAGES.github_init_error, &[("error", &format!("{error:#}"))]))
            }
        };
        if let Some(text) = announce
            && let Err(error) = message_manager.send(&text).await
        {
            log::error!("Message d'initialisation GitHub non envoyé : {error}");
        }
        // Premier passage tout de suite : envoie les issues ouvertes pendant que le bot était éteint.
        send_github_news(&message_manager, &watcher).await;
        scheduler.add(github_issues(message_manager.clone(), watcher)?).await?;
    }
    if let Some(watcher) = modrinth_watcher {
        // Même principe que GitHub : on mémorise d'abord, on n'annonce que les changements.
        let announce = match watcher.init().await {
            Ok(None) => None,
            Ok(Some(summary)) => {
                Some(fill(&MESSAGES.modrinth_init, &[("count", &summary.count), ("pending", &summary.pending)]))
            }
            Err(error) => {
                log::error!("Initialisation du suivi Modrinth impossible : {error:#}");
                Some(fill(&MESSAGES.modrinth_init_error, &[("error", &format!("{error:#}"))]))
            }
        };
        if let Some(text) = announce
            && let Err(error) = message_manager.send(&text).await
        {
            log::error!("Message d'initialisation Modrinth non envoyé : {error}");
        }
        send_modrinth_news(&message_manager, &watcher).await;
        scheduler.add(modrinth_status(message_manager.clone(), watcher)?).await?;
    }
    if let Some(stats) = modrinth {
        scheduler.add(modrinth_report(message_manager, stats)?).await?;
    }

    scheduler.start().await?;
    Ok(scheduler)
}

/// Toutes les 10 minutes : les nouvelles issues ouvertes par d'autres sur tes dépôts.
fn github_issues(message_manager: MessageManager, watcher: GithubWatcher) -> anyhow::Result<Job> {
    // "0 */10 * * * *" = à 0 seconde, toutes les 10 minutes.
    let job = Job::new_async_tz("0 */10 * * * *", Paris, move |_id, _scheduler| {
        let message_manager = message_manager.clone();
        let watcher = watcher.clone();
        Box::pin(async move { send_github_news(&message_manager, &watcher).await })
    })?;
    Ok(job)
}

/// Vérifie GitHub et envoie un message Telegram par nouvelle issue.
async fn send_github_news(message_manager: &MessageManager, watcher: &GithubWatcher) {
    for text in watcher.check().await {
        if let Err(error) = message_manager.send(&text).await {
            log::error!("Notification GitHub non envoyée : {error}");
        }
    }
}

/// Toutes les 10 minutes : les projets validés, refusés ou retenus par Modrinth.
fn modrinth_status(message_manager: MessageManager, watcher: ModrinthWatcher) -> anyhow::Result<Job> {
    let job = Job::new_async_tz("0 */10 * * * *", Paris, move |_id, _scheduler| {
        let message_manager = message_manager.clone();
        let watcher = watcher.clone();
        Box::pin(async move { send_modrinth_news(&message_manager, &watcher).await })
    })?;
    Ok(job)
}

/// Vérifie Modrinth et envoie un message Telegram par décision. Une décision dont l'envoi
/// échoue n'est pas confirmée : elle sera renvoyée à la prochaine vérification.
async fn send_modrinth_news(message_manager: &MessageManager, watcher: &ModrinthWatcher) {
    for change in watcher.check().await {
        match message_manager.send(&change.text).await {
            Ok(()) => watcher.confirm(change),
            Err(error) => log::error!("Alerte de validation Modrinth non envoyée : {error}"),
        }
    }
}

/// Tous les jours à 09:00 : le bilan Modrinth de la veille.
fn modrinth_report(message_manager: MessageManager, stats: ModrinthStats) -> anyhow::Result<Job> {
    let job = Job::new_async_tz("0 0 9 * * *", Paris, move |_id, _scheduler| {
        let message_manager = message_manager.clone();
        let stats = stats.clone();
        Box::pin(async move {
            let text = match stats.yesterday_report().await {
                Ok(report) => report,
                Err(error) => {
                    log::error!("Bilan Modrinth impossible : {error:#}");
                    // On prévient quand même : un token expiré passerait sinon inaperçu.
                    fill(&MESSAGES.modrinth_error, &[("error", &error)])
                }
            };
            if let Err(error) = message_manager.send(&text).await {
                log::error!("Bilan Modrinth non envoyé : {error}");
            }
        })
    })?;
    Ok(job)
}

/// -------------------
/// TEST
/// -------------------
#[cfg(test)]
mod tests {
    #[test]
    fn messages_file_is_valid() {
        super::check_messages();
    }
}
