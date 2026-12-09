# M.A.T.H.E.O

Assistant du quotidien en Rust qui parle sur Telegram, reçoit des infos via une API et lance des tâches quotidiennes.

```bash
cargo run
```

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
- Les issues GitHub déjà vues sont gardées dans le volume `matheo-data` : elles survivent aux mises à jour. `docker compose down -v` les efface.
