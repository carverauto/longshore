# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0

# longshore-cached, built from this checkout: docker build -f deploy/cache/Dockerfile .
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release -p longshore_s3_cache --bin longshore-cached

FROM debian:bookworm-slim
COPY --from=build /src/target/release/longshore-cached /usr/local/bin/longshore-cached
ENTRYPOINT ["/usr/local/bin/longshore-cached"]
CMD ["/etc/longshore/cached.conf"]
