# dozzle-reporting — image de production du port Rust (ticket 4216, U8).
#
# Le binaire est CONSTRUIT PAR LA CI (workflow rust.yml, artefact v4 `dozzle-reporting`, sha256 imprimé par le job) ; `docker build` n'emballe, il ne compile rien
# (même schéma que vault-rag et paperlessngx-notifier ; jamais de cargo ni de docker build Rust sur un hôte). Contexte de construction :
#   <ce dépôt à la révision de la CI : Dockerfile + web/>  +  dozzle-reporting (binaire de l'artefact, à la racine du contexte)
#
# Base ÉPINGLÉE par digest (debian:trixie-slim publiée le 2026-11-23, plus de 7 jours ; la même que vault-rag et paperlessngx-notifier). Binaire glibc construit sur bookworm
# (2.36) : compatible trixie (2.41). `tzdata` : écart 19 (le port lit les fichiers TZif, Node embarquait ICU). `ca-certificates` : la racine TLS du système, en plus des racines
# embarquées de rustls (écart 56) ; `TLS_CA_FILE` reste disponible pour une racine privée.
FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0

RUN apt-get update \
 && apt-get install -y --no-install-recommends tzdata ca-certificates \
 && apt-get install -y --no-install-recommends --only-upgrade libzstd1 libc6 libc-bin login.defs passwd \
 && rm -rf /var/lib/apt/lists/* \
 && mkdir -p /data /app && chown 1000:1000 /data

COPY dozzle-reporting /usr/local/bin/dozzle-reporting
COPY web /app/web

ENV DB_PATH=/data/dozzle-reporting.db PORT=8095 WEB_DIR=/app/web ZONEINFO_DIR=/usr/share/zoneinfo
WORKDIR /app
# uid 1000 = propriétaire de ./data (monté en /data) sur vm-docker, comme l'utilisateur `node` de l'ancienne image.
USER 1000:1000
VOLUME ["/data"]
EXPOSE 8095
# Pas de wget ni de curl dans la base : sonde /healthz par /dev/tcp de bash.
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --retries=3 \
  CMD ["bash","-c","exec 3<>/dev/tcp/127.0.0.1/8095 && printf 'GET /healthz HTTP/1.0\\r\\n\\r\\n' >&3 && head -n1 <&3 | grep -q ' 200 '"]
CMD ["/usr/local/bin/dozzle-reporting"]
