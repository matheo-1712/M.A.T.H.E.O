//! Les tâches qui se lancent toutes seules, à heure fixe.

use chrono_tz::Europe::Paris;
use matheo_github::GithubWatcher;
use matheo_telegram::MessageManager;
use tokio_cron_scheduler::{Job, JobScheduler};

/// Crée le planificateur, y ajoute les tâches et le démarre.
///
/// `github` vaut `None` si la surveillance GitHub n'est pas configurée dans le `.env`.
pub async fn start(message_manager: MessageManager, github: Option<GithubWatcher>) -> anyhow::Result<JobScheduler> {
    let scheduler = JobScheduler::new().await?;

    scheduler.add(good_morning(message_manager.clone())?).await?;
    if let Some(watcher) = github {
        // Premier passage tout de suite : envoie les issues ouvertes pendant que le bot était éteint.
        send_github_news(&message_manager, &watcher).await;
        scheduler.add(github_issues(message_manager, watcher)?).await?;
    }

    scheduler.start().await?;
    Ok(scheduler)
}

/// Tous les jours à 08:00 : un petit bonjour.
fn good_morning(message_manager: MessageManager) -> anyhow::Result<Job> {
    // Format : seconde minute heure jour-du-mois mois jour-de-la-semaine
    // "0 0 8 * * *" = tous les jours à 08:00:00 (heure de Paris).
    let job = Job::new_async_tz("0 0 8 * * *", Paris, move |_id, _scheduler| {
        let message_manager = message_manager.clone();
        Box::pin(async move {
            let text = "☀️ Bonjour ! Une nouvelle journée commence.";
            if let Err(error) = message_manager.send(text).await {
                log::error!("Message du matin non envoyé : {error}");
            }
        })
    })?;
    Ok(job)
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
