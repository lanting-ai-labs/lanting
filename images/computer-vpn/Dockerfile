FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        iproute2 \
        iptables \
        python3 \
        util-linux \
        wireguard-tools \
    && rm -rf /var/lib/apt/lists/*

COPY images/computer-egress/proxy.py /app/proxy.py
COPY images/computer-vpn/entrypoint.sh /usr/local/bin/lanting-vpn-entrypoint
RUN chmod 0755 /usr/local/bin/lanting-vpn-entrypoint

EXPOSE 3128
ENTRYPOINT ["/usr/local/bin/lanting-vpn-entrypoint"]
