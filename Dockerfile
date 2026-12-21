# syntax=docker/dockerfile:1.7
#
# Unified multi-target Dockerfile with 4-layer caching:
#   Layer 1 (deps-musl / deps-glibc): crates.io dependencies only (immune to workspace code and version bumps)
#   Layer 2 (common-musl / common-glibc): proxy-common shared crate
#   Layer 3/4 (build-*): each proxy binary built independently without touching siblings
#   Runtime: minimal runtime images per binary

FROM mirror.gcr.io/library/rust:1.99.1-alpine3.24 AS base-musl
RUN apk add --no-cache musl-dev cmake make perl gcc
WORKDIR /build

FROM scratch AS manifests
COPY Cargo.toml Cargo.lock ./
COPY proxy-common/Cargo.toml proxy-common/Cargo.toml
COPY simple-proxy/Cargo.toml simple-proxy/Cargo.toml
COPY simple-ipv6-proxy/Cargo.toml simple-ipv6-proxy/Cargo.toml
COPY intermediate-proxy/Cargo.toml intermediate-proxy/Cargo.toml
COPY tor-proxy/Cargo.toml tor-proxy/Cargo.toml

FROM base-musl AS skeleton
COPY --from=manifests / /src/
RUN mkdir -p /skeleton \
    && for f in Cargo.toml proxy-common/Cargo.toml simple-proxy/Cargo.toml simple-ipv6-proxy/Cargo.toml intermediate-proxy/Cargo.toml tor-proxy/Cargo.toml; do \
         mkdir -p "/skeleton/$(dirname "$f")" \
         && awk ' \
              /^\[/ { sec = $0 } \
              (sec == "[package]" || sec == "[workspace.package]") && /^version *= *"/ { print "version = \"0.0.0\""; next } \
              /path *= *"/ { gsub(/version *= *"[^"]*" *, */, ""); gsub(/, *version *= *"[^"]*"/, "") } \
              { print } \
            ' "/src/$f" > "/skeleton/$f"; \
       done \
    && awk ' \
         BEGIN { RS = ""; ORS = "\n\n" } \
         /^\[\[package\]\]/ && !/\nsource = / { sub(/\nversion = "[^"]*"/, "\nversion = \"0.0.0\"") } \
         { print } \
       ' /src/Cargo.lock > /skeleton/Cargo.lock \
    && mkdir -p /skeleton/proxy-common/src /skeleton/simple-proxy/src /skeleton/simple-ipv6-proxy/src /skeleton/intermediate-proxy/src /skeleton/tor-proxy/src \
    && : > /skeleton/proxy-common/src/lib.rs \
    && printf 'fn main() {}\n' > /skeleton/simple-proxy/src/main.rs \
    && printf 'fn main() {}\n' > /skeleton/simple-ipv6-proxy/src/main.rs \
    && printf 'fn main() {}\n' > /skeleton/intermediate-proxy/src/main.rs \
    && printf 'fn main() {}\n' > /skeleton/tor-proxy/src/main.rs

# === Layer 1 (musl): crates.io dependencies ===
FROM base-musl AS deps-musl
COPY --from=skeleton /skeleton ./
RUN --mount=type=cache,id=proxy-cargo-reg,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=proxy-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    cargo build --release -p tor-proxy

# === Layer 2 (musl): proxy-common ===
FROM deps-musl AS common-musl
COPY proxy-common/src ./proxy-common/src
RUN --mount=type=cache,id=proxy-cargo-reg,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=proxy-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    find proxy-common/src -type f -exec touch {} + \
    && cargo build --release --lib -p proxy-common

# === Layer 4 (musl): tor-proxy ===
FROM common-musl AS build-tor-proxy
COPY tor-proxy/src ./tor-proxy/src
RUN --mount=type=cache,id=proxy-cargo-reg,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=proxy-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    find tor-proxy/src -type f -exec touch {} + \
    && cargo build --release -p tor-proxy \
    && mkdir -p /out \
    && cp target/release/tor-proxy /out/

# === Layer 1 (glibc): crates.io dependencies ===
FROM mirror.gcr.io/library/rust:1.99.1-bookworm AS base-glibc
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
        cmake make perl git golang-go clang libclang-dev pkg-config \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /build

FROM base-glibc AS deps-glibc
COPY --from=skeleton /skeleton ./
RUN --mount=type=cache,id=proxy-cargo-reg,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=proxy-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    cargo build --release -p simple-proxy -p simple-ipv6-proxy -p intermediate-proxy

# === Layer 2 (glibc): proxy-common ===
FROM deps-glibc AS common-glibc
COPY proxy-common/src ./proxy-common/src
RUN --mount=type=cache,id=proxy-cargo-reg,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=proxy-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    find proxy-common/src -type f -exec touch {} + \
    && cargo build --release --lib -p proxy-common

# === Layer 4 (glibc): independent proxy binaries ===
FROM common-glibc AS build-simple-proxy
COPY simple-proxy/src ./simple-proxy/src
RUN --mount=type=cache,id=proxy-cargo-reg,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=proxy-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    find simple-proxy/src -type f -exec touch {} + \
    && cargo build --release -p simple-proxy \
    && mkdir -p /out \
    && cp target/release/simple-proxy /out/

FROM common-glibc AS build-simple-ipv6-proxy
COPY simple-ipv6-proxy/src ./simple-ipv6-proxy/src
RUN --mount=type=cache,id=proxy-cargo-reg,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=proxy-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    find simple-ipv6-proxy/src -type f -exec touch {} + \
    && cargo build --release -p simple-ipv6-proxy \
    && mkdir -p /out \
    && cp target/release/simple-ipv6-proxy /out/

FROM common-glibc AS build-intermediate-proxy
COPY intermediate-proxy/src ./intermediate-proxy/src
RUN --mount=type=cache,id=proxy-cargo-reg,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=proxy-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    find intermediate-proxy/src -type f -exec touch {} + \
    && cargo build --release -p intermediate-proxy \
    && mkdir -p /out \
    && cp target/release/intermediate-proxy /out/

# === Runtime images ===

FROM mirror.gcr.io/library/debian:12-slim AS simple-proxy
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build-simple-proxy /out/simple-proxy /usr/local/bin/
CMD ["simple-proxy"]

FROM mirror.gcr.io/library/debian:12-slim AS simple-ipv6-proxy
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build-simple-ipv6-proxy /out/simple-ipv6-proxy /usr/local/bin/
CMD ["simple-ipv6-proxy"]

FROM mirror.gcr.io/library/debian:12-slim AS intermediate-proxy
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && mkdir -p /var/cache/acme
COPY --from=build-intermediate-proxy /out/intermediate-proxy /usr/local/bin/
VOLUME ["/var/cache/acme"]
CMD ["intermediate-proxy"]

FROM mirror.gcr.io/library/alpine:3.21 AS tor-proxy
COPY --from=build-tor-proxy /out/tor-proxy /usr/local/bin/
CMD ["tor-proxy"]
