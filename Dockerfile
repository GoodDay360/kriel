# syntax=docker/dockerfile:1
#
# Kriel container image: one static binary with the web dashboard embedded.
# Kriel manages apps as plain processes inside this same container; it never
# launches Docker containers, needs no Docker socket and never shells out.
#
# Stages:
#   frontend-builder  builds frontend/dist on the build platform
#   frontend          nginx serving frontend/dist (for the separate-services compose variant)
#   backend-builder   cross-compiles the static musl `kriel` binary for TARGETPLATFORM
#   final             scratch image containing only /kriel
#
# Default target: final. BuildKit/buildx is required. Examples:
#   docker build -t kriel .                                        # host architecture
#   docker buildx build --platform linux/amd64,linux/arm/v7 -t kriel .
#
# The backend builder runs on the build platform (amd64 or arm64) and cross-compiles
# with tonistiigi/xx for linux/amd64 (x86_64-musl) and linux/arm/v7 (armv7-musleabihf),
# so the armv7 image does not depend on a rust:*-alpine arm/v7 base image or QEMU for
# compilation.

FROM --platform=$BUILDPLATFORM node:22-alpine AS frontend-builder
WORKDIR /src/frontend

COPY frontend/package*.json ./
RUN npm ci --no-audit --no-fund

COPY frontend/ ./
# The root .dockerignore keeps host-local dist/.env/node_modules out; remove any leftovers too.
RUN rm -rf dist .env .env.local \
    .env.development .env.development.local \
    .env.production .env.production.local \
    .env.test .env.test.local

# Baked into the JS bundle at build time. Empty (default) = same origin as the
# page; set to e.g. https://api.example.com when hosting the frontend separately.
ARG VITE_API_BASE_URL=
ENV VITE_API_BASE_URL=${VITE_API_BASE_URL}

RUN npm run build


FROM nginx:alpine AS frontend
COPY --from=frontend-builder /src/frontend/dist/ /usr/share/nginx/html/
COPY frontend/nginx.conf /etc/nginx/conf.d/default.conf
EXPOSE 80


FROM --platform=$BUILDPLATFORM tonistiigi/xx:1.6.1 AS xx

FROM --platform=$BUILDPLATFORM rust:1-alpine AS backend-builder
COPY --from=xx / /
RUN apk add --no-cache clang lld
ARG TARGETPLATFORM
# Target-architecture C compiler/sysroot for the bundled SQLite C amalgamation.
RUN xx-apk add --no-cache gcc musl-dev
WORKDIR /src

# Cargo.toml, Cargo.lock and the workspace crates live under backend/.
COPY backend/ ./backend/
# rust-embed in crates/kriel embeds ../../web-dist relative to the crate,
# which resolves to /src/backend/web-dist (inside the mounted backend workspace for cross).
COPY --from=frontend-builder /src/frontend/dist/ ./backend/web-dist/
RUN rm -rf /src/backend/target /src/backend/.env

WORKDIR /src/backend
# Add the Rust target triple selected for TARGETPLATFORM, then cross-compile.
RUN rustup target add "$(xx-cargo --print-target-triple)"
RUN xx-cargo build --release --locked --bin kriel \
    && cp "target/$(xx-cargo --print-target-triple)/release/kriel" /kriel \
    && xx-verify --static /kriel


FROM scratch AS final
COPY --from=backend-builder /kriel /kriel
# Configuration comes from environment variables (see docker-compose.yml).
# backend/.env is not baked into the image.
ENV KRIEL_DATA_DIR=/data \
    KRIEL_SERVER_HOST=0.0.0.0 \
    KRIEL_SERVER_PORT=8080
# 8080: dashboard/API. 4000-4099: default KRIEL_PUBLIC_PORT_RANGE for app proxies.
EXPOSE 8080 4000-4099
VOLUME ["/data"]
ENTRYPOINT ["/kriel"]
