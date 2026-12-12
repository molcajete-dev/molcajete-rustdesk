# syntax=docker/dockerfile:1.7
#
# molcajete-rustdesk image: external RustDesk plugin server with embedded web player.

ARG RUST_VERSION=1.94
ARG DEBIAN_SUITE=trixie
ARG BUN_VERSION=1.4.0

# ---------------------------------------------------------------------------
FROM oven/bun:${BUN_VERSION} AS web-build
WORKDIR /src/web
COPY web/package.json web/bun.lock ./
RUN bun install --frozen-lockfile
COPY web/ ./
RUN set -eux; \
    bun run typecheck; \
    bun run build; \
    mkdir -p /out; \
    cp -r dist /out/web; \
    chmod -R a+rX /out

# ---------------------------------------------------------------------------
FROM rust:${RUST_VERSION}-${DEBIAN_SUITE} AS server-build
ARG CARGO_PROFILE=release
WORKDIR /src
COPY . .
COPY --from=web-build /out/web /src/web/dist
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    set -eux; \
    cargo build --locked --profile "${CARGO_PROFILE}"; \
    mkdir -p /out/bin; \
    cp "target/${CARGO_PROFILE}/molcajete-rustdesk" /out/bin/; \
    chmod -R a+rX /out

# ---------------------------------------------------------------------------
FROM debian:${DEBIAN_SUITE}-slim AS runtime
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates tini \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home-dir /nonexistent --shell /usr/sbin/nologin molcajete
LABEL org.opencontainers.image.source="https://github.com/molcajete-dev/molcajete-rustdesk" \
      org.opencontainers.image.url="https://github.com/molcajete-dev/molcajete-rustdesk" \
      org.opencontainers.image.licenses="AGPL-3.0-or-later" \
      org.opencontainers.image.vendor="molcajete-dev" \
      org.opencontainers.image.title="molcajete-rustdesk" \
      org.opencontainers.image.description="RustDesk external protocol plugin for molcajete"
COPY --from=server-build /out/bin/molcajete-rustdesk /usr/local/bin/molcajete-rustdesk
ENTRYPOINT ["/usr/bin/tini", "--"]
ENV MOLCAJETE_RUSTDESK_LISTEN=0.0.0.0:4834
USER molcajete
EXPOSE 4834
CMD ["molcajete-rustdesk"]
