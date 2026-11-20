# Stock Ubuntu 24.04 OpenSSH: the external sftp-server, default config, bash with the stock
# (quiet) .bashrc. A second sshd differs only in a Subsystem path that does not exist.
FROM ubuntu:24.04
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends openssh-server >/dev/null \
 && rm -rf /var/lib/apt/lists/* && mkdir -p /run/sshd \
 && useradd -m -s /bin/bash test && echo test:test | chpasswd \
 && grep -qx 'Subsystem[[:space:]]*sftp[[:space:]]*/usr/lib/openssh/sftp-server' /etc/ssh/sshd_config \
 && sed 's|^Subsystem.*|Subsystem sftp /nonexistent/sftp-server|' /etc/ssh/sshd_config > /etc/ssh/missing.conf
COPY --chmod=755 entrypoint.sh /entrypoint.sh
ENTRYPOINT ["/entrypoint.sh"]
