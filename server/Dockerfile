FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM ubuntu:24.04
RUN useradd --system --no-create-home vrcu && install -d -o vrcu -m 700 /data
COPY --from=build /src/target/release/vrcu-server /usr/local/bin/
USER vrcu
ENV VRCU_DATA=/data
VOLUME /data
EXPOSE 7842/udp 7842/tcp
ENTRYPOINT ["vrcu-server"]
