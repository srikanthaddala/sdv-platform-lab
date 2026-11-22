# Gateway + web client image. Build context is the repository root.
FROM rust:1-bookworm AS build
RUN rustup target add wasm32-unknown-unknown \
 && cargo install wasm-bindgen-cli --version 0.2.130 --locked
WORKDIR /src
COPY . .
RUN cargo build --release -p gateway --bin sdv-gateway \
 && cargo run --release -p xtask -- web \
 && cargo run --release -p xtask -- gen

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 sdv
COPY --from=build /src/target/release/sdv-gateway /usr/local/bin/sdv-gateway
COPY --from=build /src/web /srv/web
COPY --from=build /src/generated /etc/sdv
USER sdv
ENTRYPOINT ["/usr/local/bin/sdv-gateway"]
