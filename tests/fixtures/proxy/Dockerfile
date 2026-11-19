# microsocks is in no stable Alpine repository, so it is built from a pinned, checksummed release.
FROM alpine:3.20.3 AS build
ARG MICROSOCKS_VERSION=1.0.5
ARG MICROSOCKS_SHA256=939d1851a18a4c03f3cc5c92ff7a50eaf045da7814764b4cb9e26921db15abc8
RUN apk add --no-cache build-base curl \
 && curl -fsSL -o /ms.tgz "https://github.com/rofl0r/microsocks/archive/refs/tags/v${MICROSOCKS_VERSION}.tar.gz" \
 && echo "${MICROSOCKS_SHA256}  /ms.tgz" | sha256sum -c - \
 && tar xzf /ms.tgz && make -C "microsocks-${MICROSOCKS_VERSION}" \
 && install -m 755 "microsocks-${MICROSOCKS_VERSION}/microsocks" /microsocks

FROM alpine:3.20.3
RUN apk add --no-cache tinyproxy
COPY --from=build /microsocks /usr/local/bin/microsocks
COPY tinyproxy.conf /etc/tinyproxy.conf
COPY entrypoint.sh /entrypoint.sh
ENTRYPOINT ["/entrypoint.sh"]
