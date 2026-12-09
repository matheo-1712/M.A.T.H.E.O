use matheo_messages::fill;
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
}

/// Appelée automatiquement à chaque commande reçue sur Telegram.
pub async fn reply(bot: Bot, msg: Message, cmd: Command, chat_id: ChatId) -> ResponseResult<()> {
    if chat_id != msg.chat.id {
        return Ok(()); // Ignore les messages qui ne viennent pas de toi.
    }
    // Les textes viennent de messages.toml (sauf /help, généré depuis les commentaires ci-dessus).
    let text = match cmd {
        Command::Start => MESSAGES.start.clone(),
        Command::Help => Command::descriptions().to_string(),
        Command::Ping => MESSAGES.ping.clone(),
        Command::Id => fill(&MESSAGES.chat_id, &[("chat_id", &msg.chat.id)]),
    };

    crate::send_with_retry(&bot, msg.chat.id, &text).await
}