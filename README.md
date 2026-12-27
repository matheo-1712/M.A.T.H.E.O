# M.A.T.H.E.O

Assistant du quotidien en Rust qui parle sur Telegram, reçoit des infos via une API et lance des tâches quotidiennes.

```bash
cargo run
```

## Commandes Telegram

| Commande | Réponse |
|---|---|
| `/help` | La liste des commandes |
| `/ping` | Vérifie que le bot est réveillé |
| `/id` | L'identifiant de la conversation |
| `/modrinth` | Le bilan Modrinth d'hier |
| `/modrinth 3` | Le bilan d'il y a 3 jours (de 1 à 365) |
| `/modrinth semaine` | Le total des 7 derniers jours complets |
| `/modrinth total` | Tout depuis la création de ton premier projet, détaillé projet par projet, avec ta part des revenus |

`/modrinth` demande un `MODRINTH_TOKEN` dans le `.env`, comme le bilan automatique de 9h.

Tous ces bilans comptent aussi les projets de tes organisations, à condition que `MODRINTH_USERNAME` soit rempli : sans lui, seuls les projets dont tu es directement membre sont comptés, et `/modrinth total` est indisponible. Les revenus d'un projet sont ceux de toute son équipe ; seul `/modrinth total` indique en plus ce que tu as gagné toi.

## Alerte de validation Modrinth

Toutes les 10 minutes, le bot regarde si un de tes projets vient d'être validé, refusé ou retenu par les modérateurs, et te prévient. Pour l'activer :

1. mets ton pseudo Modrinth dans `MODRINTH_USERNAME` (`.env`) ;
2. ajoute les droits « Read projects » et « Read organizations » à ton token. Sans eux, Modrinth cache les projets en attente ou refusés **sans renvoyer d'erreur**.

Au premier lancement, le bot annonce combien de projets il suit et combien sont en attente : c'est le moyen de vérifier que les droits sont bien là. Les projets de tes organisations Modrinth sont suivis aussi.

## Modifier les messages

Aucun texte envoyé sur Telegram n'est écrit dans le code : chaque crate a son fichier `messages.toml`.

| Fichier | Messages |
|---|---|
| `crates/matheo/messages.toml` | Message de démarrage |
| `crates/matheo-telegram/messages.toml` | Réponses à /start, /ping, /id, erreurs de /modrinth |
| `crates/matheo-api/messages.toml` | Notifications reçues via `POST /notify` |
| `crates/matheo-scheduler/messages.toml` | Bonjour de 8h, erreur du bilan Modrinth |
| `crates/matheo-github/messages.toml` | Nouvelles issues GitHub |
| `crates/matheo-modrinth/messages.toml` | Bilan Modrinth, à 9h et avec /modrinth (y compris noms des jours et des mois), alerte de validation |

Les `{mots}` entre accolades sont remplacés au moment de l'envoi ; chaque fichier explique lesquels sont disponibles.
Les fichiers sont inclus dans le programme à la compilation : après une modification, lance `cargo test` pour vérifier, puis recompile (`docker compose up -d --build` sur le VPS). Si un fichier est mal écrit, le bot refuse de démarrer et indique lequel.

Seul le texte de `/help` reste dans le code : il est généré à partir des commentaires `///` de `crates/matheo-telegram/src/commands.rs`.

## Déployer sur un VPS avec Docker

Sur le VPS (Docker et le plugin Compose installés) :

```bash
git clone https://github.com/matheo-1712/M.A.T.H.E.O.git
cd M.A.T.H.E.O
cp .env.example .env
nano .env                      # remplis le token Telegram, le chat_id, API_KEY, GITHUB_USERNAME…
docker compose up -d --build   # compile puis lance le bot en arrière-plan
```

⚠️ Arrête le bot sur ton PC avant : un même bot Telegram ne peut pas être lancé deux fois en même temps.

| Action | Commande |
|---|---|
| Voir les logs | `docker compose logs -f` |
| Mettre à jour | `git pull && docker compose up -d --build` |
| Redémarrer | `docker compose restart` |
| Arrêter | `docker compose down` |

- L'API écoute sur `127.0.0.1:3000` : seulement joignable depuis le VPS. Pour l'exposer, passe par un reverse proxy (Nginx, Caddy) ou change le port dans `docker-compose.yml`.
- Les issues GitHub déjà vues et le statut des projets Modrinth sont gardés dans le volume `matheo-data` : ils survivent aux mises à jour. `docker compose down -v` les efface.
