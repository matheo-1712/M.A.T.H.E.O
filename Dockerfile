# syntax=docker/dockerfile:1

# =========================================
# Étape 1 : compiler le programme
# =========================================
FROM rust:1.99-slim-trixie AS builder

# reqwest et teloxide utilisent OpenSSL : il faut ses fichiers de développement pour compiler.
RUN apt-get update \
    && apt-get install -y --no-install-recommends pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY . .

# Les "cache mounts" gardent les crates téléchargées et la compilation entre deux builds :
# une mise à jour ne recompile que ce qui a changé.
# Le dossier target/ n'existe que pendant ce RUN, d'où la copie du binaire.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/app/target \
    cargo build --release --locked --bin matheo \
    && cp target/release/matheo /usr/local/bin/matheo

# =========================================
# Étape 2 : l'image finale, sans Rust ni code source
# =========================================
FROM debian:trixie-slim

# ca-certificates : pour parler en HTTPS à Telegram et GitHub. libssl3t64 : OpenSSL.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libssl3t64 \
    && rm -rf /var/lib/apt/lists/*

# Le bot ne tourne pas en root. /data accueille github_seen.json (voir docker-compose.yml).
RUN useradd --system --uid 10001 matheo \
    && mkdir /data \
    && chown matheo /data

COPY --from=builder /usr/local/bin/matheo /usr/local/bin/matheo

USER matheo
WORKDIR /data
EXPOSE 3000
CMD ["matheo"]
