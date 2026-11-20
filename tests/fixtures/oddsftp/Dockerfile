# One sshd per port, each configured the way a real server breaks (or almost breaks) SFTP.
FROM alpine:3.20.3
RUN apk add --no-cache openssh-server-pam openssh-sftp-server \
 && adduser -D -s /bin/sh test && echo test:test | chpasswd \
 && printf '#!/bin/sh\necho "Welcome to chatty"\nexec /bin/sh "$@"\n' > /usr/local/bin/chattysh \
 && chmod 755 /usr/local/bin/chattysh && echo /usr/local/bin/chattysh >> /etc/shells \
 && adduser -D -s /usr/local/bin/chattysh chatty && echo chatty:chatty | chpasswd
COPY base.conf /etc/ssh/base.conf
COPY --chmod=755 entrypoint.sh /entrypoint.sh
ENTRYPOINT ["/entrypoint.sh"]
