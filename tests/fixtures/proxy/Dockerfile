FROM alpine:3.20.3
# microsocks is in no stable Alpine repository, only edge/testing.
RUN apk add --no-cache tinyproxy \
 && apk add --no-cache microsocks --repository=https://dl-cdn.alpinelinux.org/alpine/edge/testing
COPY tinyproxy.conf /etc/tinyproxy.conf
COPY entrypoint.sh /entrypoint.sh
ENTRYPOINT ["/entrypoint.sh"]
