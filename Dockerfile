# Takewhale Multi-Arch Docker Image
# Supports linux/amd64 and linux/arm64

FROM debian:bookworm-slim

# Install runtime dependencies
RUN apt-get update && apt-get install -y \
    ca-certificates \
    libssl3 \
    && rm -rf /var/lib/apt/lists/*

# Set up non-root user
RUN useradd -m -u 1000 -s /bin/bash takewhale

# Copy binaries based on target architecture.
# Binaries are pre-extracted by the CI workflow into docker-binaries/{amd64,arm64}/
ARG TARGETARCH
COPY --chmod=755 docker-binaries/${TARGETARCH}/takewhale /usr/local/bin/takewhale
COPY --chmod=755 docker-binaries/${TARGETARCH}/takewhale-server /usr/local/bin/takewhale-server

# Switch to non-root user
USER takewhale
WORKDIR /home/takewhale

# Set up volume for repositories
VOLUME ["/data"]

# Entrypoint
ENTRYPOINT ["/usr/local/bin/takewhale"]
CMD ["--help"]
