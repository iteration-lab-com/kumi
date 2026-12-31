# Multi-stage production Dockerfile for a Kumi app.
# Build from your app folder (the folder with kumi.toml):
#   docker build -f Dockerfile --build-arg APP_NAME=my-app -t my-app .
# Run:
#   docker run -p 8080:8080 -v my-app-data:/data \
#     -e KUMI_SECRET="$(openssl rand -hex 32)" \
#     -e KUMI_DB=/data/app.db my-app

FROM rust:1.101-slim-bookworm AS builder
ARG APP_NAME=app
ARG KUMI_RELEASES=""

RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential ca-certificates curl pkg-config mold \
    && rm -rf /var/lib/apt/lists/*

# Install kumi (defaults to https://getkumi.dev/install.sh; pass --build-arg KUMI_RELEASES=... for a private mirror,
# or replace this RUN with `COPY kumi /usr/local/bin/kumi`).
RUN if [ -n "$KUMI_RELEASES" ]; then \
      curl -fsSL "$KUMI_RELEASES/install.sh" | KUMI_RELEASES="$KUMI_RELEASES" KUMI_HOME=/usr/local sh; \
    else \
      curl -fsSL https://getkumi.dev/install.sh | KUMI_HOME=/usr/local sh; \
    fi

WORKDIR /src
COPY . .
RUN kumi check && kumi build --release \
 && cp ".kumi/release/${APP_NAME}" /usr/local/bin/app

# Final image: minimal Debian runtime, no Rust toolchain, no source files, non-root user.
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --home-dir /data kumi \
    && mkdir -p /data && chown kumi:kumi /data

COPY --from=builder /usr/local/bin/app /usr/local/bin/app

USER kumi
WORKDIR /data
ENV KUMI_ADDR=0.0.0.0:8080 \
    KUMI_DB=/data/app.db

EXPOSE 8080
VOLUME ["/data"]

# Built-in health endpoint answers 200 {"ok":true} even when / requires sign-in.
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
  CMD ["/bin/bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/8080 && printf 'GET /_kumi/health HTTP/1.0\\r\\nHost: localhost\\r\\n\\r\\n' >&3 && head -n1 <&3 | grep -q ' 200 '"]

ENTRYPOINT ["/usr/local/bin/app"]
