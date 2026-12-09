//! Tout ce qui concerne Telegram : envoyer des messages et répondre aux commandes.

mod commands;

use std::time::Duration;

use teloxide::{prelude::*, RequestError};

/// Nombre d'essais au total pour envoyer un message (le premier compris).
const MAX_TENTATIVES: u32 = 3;

/// Envoie des messages au propriétaire de l'assistant (toi).
///
/// C'est le seul type que les autres crates utilisent : elles n'ont pas
/// besoin de savoir que Telegram existe.
#[derive(Clone)]
pub struct MessageManager {
    bot: Bot,
    chat_id: ChatId,
}

impl MessageManager {
    /// Crée un `MessageManager` à partir du token du bot et de ton chat_id.
    pub fn new(token: String, chat_id: i64) -> MessageManager {
        MessageManager {
            bot: Bot::new(token),
            chat_id: ChatId(chat_id),
        }
    }

    /// Envoie un message texte sur ta conversation Telegram.
    pub async fn send(&self, texte: &str) -> anyhow::Result<()> {
        send_with_retry(&self.bot, self.chat_id, texte).await?;
        Ok(())
    }

    /// Écoute les commandes Telegram et y répond. Ne s'arrête qu'avec Ctrl+C.
    pub async fn listen_for_commands(self) {
        log::info!("En attente de messages Telegram…");
        let chat_id = self.chat_id;
        commands::Command::repl(self.bot, move |bot, msg, cmd| {
            commands::reply(bot, msg, cmd, chat_id)
        })
        .await;
    }
}

/// Envoie un message, et réessaie si le réseau a coupé ou si Telegram demande d'attendre.
///
/// On ne réessaie une erreur réseau que si la connexion n'a pas pu s'établir :
/// le message n'est alors jamais parti, donc le renvoyer ne crée pas de doublon.
pub(crate) async fn send_with_retry(bot: &Bot, chat_id: ChatId, texte: &str) -> Result<(), RequestError> {
    let mut tentative = 1;
    loop {
        let error = match bot.send_message(chat_id, texte).await {
            Ok(_) => return Ok(()),
            Err(error) => error,
        };
        let attente = match &error {
            RequestError::Network(e) if e.is_connect() => Duration::from_secs(2 * u64::from(tentative)),
            RequestError::RetryAfter(secondes) => secondes.duration(),
            _ => return Err(error),
        };
        if tentative >= MAX_TENTATIVES {
            return Err(error);
        }
        log::warn!("Envoi Telegram raté (essai {tentative}/{MAX_TENTATIVES}), nouvel essai dans {attente:?} : {error}");
        tokio::time::sleep(attente).await;
        tentative += 1;
    }
}
