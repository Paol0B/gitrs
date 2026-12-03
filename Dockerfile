# gitrs image: Node only builds the UI, Rust builds the binary with the UI embedded,
# the final image has the binary and git, nothing else (spec §13).

# The UI is architecture independent: build it natively even for foreign targets.
FROM --platform=$BUILDPLATFORM docker.io/library/node:22.22-alpine3.24 AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run check-licenses && npm test && npm run build

FROM docker.io/library/rust:1.100-alpine3.24 AS build
RUN apk add --no-cache musl-dev gcc g++ make cmake perl
WORKDIR /src
# Dependencies first, in their own layer: source changes then rebuild only gitrs itself.
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src && echo 'fn main() {}' > src/main.rs \
 && cargo build --release --locked \
 && rm -rf src target/release/gitrs target/release/deps/gitrs-* target/release/.fingerprint/gitrs-*
COPY migrations migrations
COPY src src
COPY --from=web /src/web/dist web/dist
# Copied sources keep old mtimes: touch them so cargo never reuses the placeholder binary,
# and fail the build if the result is not the real gitrs.
RUN find src -type f -exec touch {} + \
 && cargo build --release --locked \
 && target/release/gitrs --version | grep -q '^gitrs '

FROM docker.io/library/alpine:3.24.4
LABEL org.opencontainers.image.title="gitrs" \
      org.opencontainers.image.description="Self-hosted GitLab-style git provider in one Rust binary: SQLite, GitLab API v4, gitlab-runner CI" \
      org.opencontainers.image.licenses="GPL-3.0-or-later" \
      org.opencontainers.image.version="1.0.2" \
      org.opencontainers.image.source="https://github.com/Paol0B/gitrs"
RUN apk add --no-cache git ca-certificates \
 && adduser -D -H -h /data -u 10001 gitrs \
 && install -d -o gitrs -g gitrs -m 0700 /data
COPY --from=build /src/target/release/gitrs /usr/local/bin/gitrs
USER 10001:10001
ENV GITRS_DATA_DIR=/data \
    GITRS_LISTEN=0.0.0.0:8080 \
    HOME=/data \
    TMPDIR=/data/tmp
VOLUME ["/data"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s CMD wget -q -O /dev/null http://127.0.0.1:8080/-/health || exit 1
ENTRYPOINT ["/usr/local/bin/gitrs"]
CMD ["serve"]
