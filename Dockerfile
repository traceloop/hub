FROM rust:1.91.1-trixie@sha256:867f1d1162913c401378a8504fb17fe2032c760dc316448766f150a130204aad AS builder

# cargo-auditable embeds the dependency list in the binary so image scanners
# (e.g. Trivy) can report vulnerable Rust crates.
RUN cargo install cargo-auditable --version 0.7.8 --locked

WORKDIR /app
COPY . .
RUN cargo auditable build --release --bin hub

FROM gcr.io/distroless/cc-debian13:debug-nonroot@sha256:c366020d90478ea2a9deee4bc99aac7517a43728d717cf3b5e1c9b61a996b68f AS runtime
WORKDIR /app
COPY --from=builder /app/target/release/hub /usr/local/bin/hub

ENV PORT 3000
EXPOSE 3000

ENTRYPOINT ["/usr/local/bin/hub"]
