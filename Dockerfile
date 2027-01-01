FROM rust:1.100.1-trixie AS build

SHELL ["/bin/bash", "-o", "pipefail", "-c"]

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates clang curl git libssl-dev lld llvm pkg-config \
    && rm -rf /var/lib/apt/lists/*
RUN curl https://mise.run | sh
ENV PATH="/root/.local/bin:${PATH}"
RUN rustup target add wasm32-unknown-unknown \
    && mise install nsh@0.11.1 \
    && cargo install wasm-bindgen-cli --version 0.2.132 --locked

WORKDIR /src
COPY . .

RUN cargo build --release --locked -p lanting-server -p lanting-worker -p lanting-cli
RUN mkdir -p /out/web \
    && if ! /root/.local/share/mise/installs/nsh/0.11.1/bin/nsh package apps/client --target web --out /out/web 2>&1 | tee /tmp/nsh-web.log; then \
        tail -80 /tmp/nsh-web.log | sed 's/^/::error::/'; \
        exit 1; \
    fi

FROM debian:trixie-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl ffmpeg libssl3t64 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home lanting

COPY --from=build /src/target/release/lanting-server /usr/local/bin/lanting-server
COPY --from=build /src/target/release/lanting-worker /usr/local/bin/lanting-worker
COPY --from=build /src/target/release/lanting-migrate /usr/local/bin/lanting-migrate
COPY --from=build /src/target/release/lanting-bootstrap /usr/local/bin/lanting-bootstrap
COPY --from=build /src/target/release/lanting-cli /usr/local/bin/lanting-cli
COPY --from=build /src/crates/store/migrations /src/crates/store/migrations
COPY --from=build /out/web/client /usr/share/lanting/web

ENV LANTING_WEB_DIR=/usr/share/lanting/web
USER lanting

EXPOSE 8080
CMD ["lanting-server"]
