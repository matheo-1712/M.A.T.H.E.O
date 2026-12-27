use matheo_messages::fill;
use matheo_modrinth::ModrinthStats;
use teloxide::{prelude::*, utils::command::BotCommands};

use crate::MESSAGES;

/// Voici ce que je sais faire :
#[derive(BotCommands, Clone)]
#[command(rename_rule = "lowercase")]
pub enum Command {
    /// Dire bonjour.
    Start,
    /// Afficher cette aide.
    Help,
    /// Vérifier que je suis réveillé.
    Ping,
    /// Afficher l'identifiant de cette conversation.
    Id,
    /// Bilan Modrinth d'hier (ou « 3 » : il y a 3 jours, « semaine » : les 7 derniers jours, « total » : depuis le début).
    Modrinth(String),
}

/// Jusqu'où /modrinth peut remonter, en jours.
const MAX_DAYS_AGO: u64 = 365;

/// La période demandée après /modrinth.
#[derive(Debug, PartialEq)]
enum Period {
    /// Une seule journée : 1 = hier, 2 = avant-hier…
    DaysAgo(u64),
    /// Les 7 derniers jours complets, additionnés.
    Week,
    /// Tout depuis le début, projet par projet.
    Total,
}

impl Period {
    /// Comprend ce qui suit /modrinth. `None` si ce n'est pas une période valide.
    fn parse(text: &str) -> Option<Period> {
        match text.trim().to_lowercase().as_str() {
            "" | "hier" => Some(Period::DaysAgo(1)),
            "semaine" => Some(Period::Week),
            "total" => Some(Period::Total),
            number => number
                .parse()
                .ok()
                .filter(|days| (1..=MAX_DAYS_AGO).contains(days))
                .map(Period::DaysAgo),
        }
    }
}

/// Appelée automatiquement à chaque commande reçue sur Telegram.
pub async fn reply(
    bot: Bot,
    msg: Message,
    cmd: Command,
    chat_id: ChatId,
    modrinth: Option<ModrinthStats>,
) -> ResponseResult<()> {
    if chat_id != msg.chat.id {
        return Ok(()); // Ignore les messages qui ne viennent pas de toi.
    }
    // Les textes viennent de messages.toml (sauf /help, généré depuis les commentaires ci-dessus).
    let text = match cmd {
        Command::Start => MESSAGES.start.clone(),
        Command::Help => Command::descriptions().to_string(),
        Command::Ping => MESSAGES.ping.clone(),
        Command::Id => fill(&MESSAGES.chat_id, &[("chat_id", &msg.chat.id)]),
        Command::Modrinth(period) => modrinth_text(modrinth.as_ref(), &period).await,
    };

    crate::send_with_retry(&bot, msg.chat.id, &text).await
}

/// La réponse à /modrinth : le bilan demandé, ou la raison pour laquelle il n'y en a pas.
async fn modrinth_text(modrinth: Option<&ModrinthStats>, period: &str) -> String {
    let Some(stats) = modrinth else {
        return MESSAGES.modrinth_disabled.clone();
    };
    let report = match Period::parse(period) {
        Some(Period::DaysAgo(days)) => stats.report_days_ago(days).await,
        Some(Period::Week) => stats.report_last_days(7).await,
        Some(Period::Total) => stats.total_report().await,
        None => return fill(&MESSAGES.modrinth_usage, &[("max_days", &MAX_DAYS_AGO)]),
    };
    report.unwrap_or_else(|error| {
        log::error!("Bilan Modrinth impossible : {error:#}");
        fill(&MESSAGES.modrinth_error, &[("error", &error)])
    })
}

/// -------------------
/// TEST
/// -------------------
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_periods() {
        assert_eq!(Period::parse(""), Some(Period::DaysAgo(1)));
        assert_eq!(Period::parse("hier"), Some(Period::DaysAgo(1)));
        assert_eq!(Period::parse(" 3 "), Some(Period::DaysAgo(3)));
        assert_eq!(Period::parse("Semaine"), Some(Period::Week));
        assert_eq!(Period::parse("Total"), Some(Period::Total));
        assert_eq!(Period::parse("365"), Some(Period::DaysAgo(365)));
    }

    #[test]
    fn rejects_invalid_periods() {
        for text in ["0", "-1", "366", "99999999999999999999", "demain", "3 jours"] {
            assert_eq!(Period::parse(text), None, "« {text} » devrait être refusé");
        }
    }

    #[test]
    fn telegram_passes_the_argument() {
        for (text, expected) in [("/modrinth", ""), ("/modrinth 3", "3"), ("/modrinth@mon_bot semaine", "semaine")] {
            match Command::parse(text, "mon_bot") {
                Ok(Command::Modrinth(argument)) => assert_eq!(argument, expected),
                _ => panic!("« {text} » n'est pas reconnu"),
            }
        }
    }

    #[tokio::test]
    async fn explains_when_disabled_or_misused() {
        assert_eq!(modrinth_text(None, "").await, MESSAGES.modrinth_disabled);
        let stats = ModrinthStats::new(matheo_modrinth::Settings {
            token: "faux".to_string(),
            username: None,
            top_projects: 3,
        });
        assert!(modrinth_text(Some(&stats), "demain").await.contains("365"));
        assert!(modrinth_text(Some(&stats), "total").await.contains("MODRINTH_USERNAME"));
    }
}
