# TermLoop Teams server image. Build from the repository root:
#   docker build -f deploy/teams/Dockerfile -t termloop-teams:local .
# Needs BuildKit (the default builder since Docker 23).

# The dashboard and termloopctl are plain JavaScript, the same for every CPU.
FROM --platform=$BUILDPLATFORM node:24.24.0-trixie-slim AS javascript
WORKDIR /src
RUN npm install --global --no-fund --no-audit pnpm@10.14.0
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml tsconfig.base.json ./
COPY patches patches
COPY contract/generated/typescript contract/generated/typescript
COPY clients/cli clients/cli
COPY clients/web clients/web
RUN --mount=type=cache,id=termloop-pnpm-store,target=/pnpm-store \
    pnpm install --frozen-lockfile --store-dir /pnpm-store \
      --filter @termloop/contract --filter @termloop/cli --filter @termloop/web
RUN pnpm --filter @termloop/cli build:bundle --outfile=/out/termloopctl.mjs \
 && pnpm --filter @termloop/web build \
 && cp -R clients/web/dist /out/web

# Same Debian release as the final image, so both use the same glibc.
FROM rust:1.90.0-slim-trixie AS rust
ARG TARGETARCH
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY resources resources
COPY contract contract
COPY spikes/r0-terminal/server spikes/r0-terminal/server
COPY modules modules
COPY apps apps
# The target directory is a cache mount, so the binaries are copied out of it.
RUN --mount=type=cache,id=termloop-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=termloop-cargo-target-${TARGETARCH},target=/src/target,sharing=locked \
    cargo build --release --locked -p termloop-server -p termloop-companion \
 && mkdir /out \
 && cp target/release/termloop-server target/release/termloop-companion /out/

# GitHub CLI: the official release archive, checked against its published
# checksum. Only the archive for the target CPU is downloaded.
FROM scratch AS gh-amd64
ADD --checksum=sha256:009e70fd99387e52be0194131aafbac111d3404970ccc0a936f77654bba5f691 \
    https://github.com/cli/cli/releases/download/v2.108.0/gh_2.108.0_linux_amd64.tar.gz /gh.tar.gz
FROM scratch AS gh-arm64
ADD --checksum=sha256:46bb1b078dc84ce817b6a14dc1eeb3e1d7c7e6c16f61a84b73ed8a2f4466df02 \
    https://github.com/cli/cli/releases/download/v2.108.0/gh_2.108.0_linux_arm64.tar.gz /gh.tar.gz
FROM gh-${TARGETARCH} AS gh-archive
FROM node:24.24.0-trixie-slim AS gh
COPY --from=gh-archive /gh.tar.gz /tmp/gh.tar.gz
RUN mkdir /out && tar -xzf /tmp/gh.tar.gz -C /out --strip-components=1 --no-same-owner

FROM node:24.24.0-trixie-slim
RUN apt-get update \
 && apt-get install --yes --no-install-recommends ca-certificates git openssh-client tini \
 && rm -rf /var/lib/apt/lists/*

# The agent CLIs are the customer's choice and are left out by default. Give
# an exact version to include one, for example
#   --build-arg CLAUDE_CODE_VERSION=2.1.356 --build-arg CODEX_VERSION=0.179.0
ARG CLAUDE_CODE_VERSION=""
ARG CODEX_VERSION=""
RUN set -eu; \
    install_cli() { \
      [ -n "$2" ] || return 0; \
      echo "$2" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || { echo "$1 needs an exact version, not '$2'" >&2; exit 1; }; \
      npm install --global --no-fund --no-audit "$1@$2"; \
      command -v "$3"; \
    }; \
    install_cli @anthropic-ai/claude-code "$CLAUDE_CODE_VERSION" claude; \
    install_cli @openai/codex "$CODEX_VERSION" codex; \
    rm -rf /root/.npm

COPY --from=gh /out/bin/gh /usr/local/bin/gh
COPY --from=rust /out/ /opt/termloop/bin/
COPY --from=javascript /out/termloopctl.mjs /opt/termloop/lib/termloopctl.mjs
COPY --from=javascript /out/web /opt/termloop/web
COPY --chmod=0755 deploy/teams/entrypoint.sh /opt/termloop/bin/entrypoint
COPY --chmod=0644 LICENSE /opt/termloop/LICENSE

# /data must belong to the user before VOLUME: Docker copies that ownership to
# a new named volume, so nothing in this image ever has to run as root.
RUN ln -s /opt/termloop/bin/termloop-server /usr/local/bin/termloop-server \
 && ln -s /opt/termloop/lib/termloopctl.mjs /usr/local/bin/termloopctl \
 && useradd --uid 10001 --user-group --no-create-home --home-dir /data/home --shell /bin/bash termloop \
 && install -d -o termloop -g termloop -m 0700 /data

ENV TERMLOOP_PRODUCT=teams \
    HOME=/data/home \
    USER=termloop \
    SHELL=/bin/bash \
    LANG=C.UTF-8 \
    TERMLOOP_STATE_DIR=/data/state \
    TERMLOOP_RUNTIME_DIR=/data/runtime \
    TERMLOOP_RUNTIME_FILE=/data/runtime/runtime.json \
    TERMLOOP_WEB_ROOT=/opt/termloop/web \
    TERMLOOP_ACCESS_PORT=43717
USER 10001:10001
WORKDIR /data
VOLUME /data

# Healthy means: the daemon answers, and the dashboard was configured once.
HEALTHCHECK --interval=30s --timeout=10s --start-period=60s --start-interval=2s --retries=3 \
  CMD test -f /data/.container/dashboard-configured && termloopctl ping >/dev/null

ENTRYPOINT ["/usr/bin/tini", "--", "/opt/termloop/bin/entrypoint"]
CMD ["termloop-server"]
