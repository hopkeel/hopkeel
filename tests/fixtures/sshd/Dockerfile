FROM alpine:3.20.3
RUN apk add --no-cache openssh-server-pam openssh-client google-authenticator git \
 && adduser -D -s /bin/sh test && echo test:test | chpasswd \
 && adduser -D -s /bin/sh open && passwd -d open \
 && adduser -D -s /bin/sh pwonly && echo pwonly:pwonly | chpasswd \
 && adduser -D -s /bin/sh otp && echo otp:otp-unused | chpasswd \
 && adduser -D -s /bin/sh otpkey && echo otpkey:otpkey-unused | chpasswd \
 && adduser -D -s /bin/sh keys && echo keys:keys-unused | chpasswd \
 && adduser -D -s /bin/sh git && echo git:git-unused | chpasswd
# Sync IT (M3 Task 6): empty bare remotes the hopkeel-ssh transport clones, pushes and fetches.
RUN for r in vault other; do git init -q --bare -b main /home/git/$r.git; done && chown -R git:git /home/git
COPY sshd_config /etc/ssh/sshd_config
COPY pam_sshd /etc/pam.d/sshd
# The TOTP key is the RFC 6238 SHA-1 test seed (public, test-only). No reuse or rate limit: tests run in parallel.
COPY --chown=otp:otp --chmod=400 otp_google_authenticator /home/otp/.google_authenticator
COPY --chown=otpkey:otpkey --chmod=400 otp_google_authenticator /home/otpkey/.google_authenticator
# Test-only stand-in for the Docker extension's IT rows (never a real docker).
COPY --chmod=755 fake-docker /usr/local/bin/docker
COPY entrypoint.sh /entrypoint.sh
ENTRYPOINT ["/entrypoint.sh"]
