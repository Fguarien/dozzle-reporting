# dozzle-reporting — image de production du port Rust (ticket 4216, U8).
#
# Le binaire est CONSTRUIT PAR LA CI (workflow rust.yml, artefact v4 `dozzle-reporting`, sha256 imprimé par le job) ; `docker build` n'emballe, il ne compile rien
# (même schéma que vault-rag et paperlessngx-notifier ; jamais de cargo ni de docker build Rust sur un hôte). Contexte de construction :
#   <ce dépôt à la révision de la CI : Dockerfile + web/>  +  dozzle-reporting (binaire de l'artefact, à la racine du contexte)
#
# 2026-12-27 (ticket 5826) : base distroless Debian 13 épinglée par digest, sans shell ni gestionnaire de paquets. Elle porte tzdata (écart 19) et ca-certificates (écart 56).
# Binaire glibc construit sur bookworm (2.36) : compatible trixie (2.41). La sonde de santé est posée par le compose (parc-hc).
FROM gcr.io/distroless/cc-debian13@sha256:d3060f1f46d2e4b2e11b5dfc1244df4402ec9f3e3cc2ecca5eae6bd1ee76890a


COPY dozzle-reporting /usr/local/bin/dozzle-reporting
COPY web /app/web

ENV DB_PATH=/data/dozzle-reporting.db PORT=8095 WEB_DIR=/app/web ZONEINFO_DIR=/usr/share/zoneinfo
WORKDIR /app
# uid 1000 = propriétaire de ./data (monté en /data) sur vm-docker, comme l'utilisateur `node` de l'ancienne image.
USER 1000:1000
VOLUME ["/data"]
EXPOSE 8095
CMD ["/usr/local/bin/dozzle-reporting"]
