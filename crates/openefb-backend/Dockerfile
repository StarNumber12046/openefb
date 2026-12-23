# syntax=docker/dockerfile:1
# Build the OpenEFB cloud service binary.
FROM rust:1.82-bookworm AS builder
WORKDIR /build
RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config libssl-dev && \
    rm -rf /var/lib/apt/lists/*
COPY . .
RUN cargo build --release --bin openefb-backend

# Run the service.
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates && \
    rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=builder /build/target/release/openefb-backend /usr/local/bin/
EXPOSE 8080
ENV OPENEFB_BACKEND_BIND=0.0.0.0:8080
ENV OPENEFB_BACKEND_DATABASE=/data/openefb-backend.sqlite
ENV OPENEFB_BACKEND_VALIDATE_URL=https://api2.efbx.io/auth/validate.php
ENV OPENEFB_BACKEND_REFRESH_URL=https://api2.efbx.io/auth/refreshTokens.php
# The operator credential file (JSON with access_token and refresh_token)
# must be mounted at this path:
ENV OPENEFB_BACKEND_OPERATOR_CREDENTIAL=/secrets/operator-credential.json
VOLUME /data
VOLUME /secrets
ENTRYPOINT ["openefb-backend"]
