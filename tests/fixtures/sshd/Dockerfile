FROM alpine:3.20.3
RUN apk add --no-cache openssh-server-pam \
 && adduser -D -s /bin/sh test && echo test:test | chpasswd \
 && adduser -D -s /bin/sh open && passwd -d open
COPY sshd_config /etc/ssh/sshd_config
COPY entrypoint.sh /entrypoint.sh
ENTRYPOINT ["/entrypoint.sh"]
