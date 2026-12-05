# One image, three targets for the Guacamole fixture: an xrdp desktop, a VNC desktop and an sshd.
# The service's command picks which one runs (see entrypoint.sh). Test-only credentials.
FROM debian:trixie-20261123-slim
RUN apt-get update \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      xrdp xorgxrdp tigervnc-standalone-server tigervnc-tools openssh-server \
      xfce4-session xfwm4 xfce4-panel xfdesktop4 xfce4-terminal xfonts-base dbus-x11 \
 && rm -rf /var/lib/apt/lists/* \
 && useradd -m -s /bin/bash desk && echo desk:desk-it-password | chpasswd \
 && echo startxfce4 > /home/desk/.xsession \
 && mkdir -p /home/desk/.config/tigervnc /run/sshd \
 && printf '#!/bin/sh\nexec startxfce4\n' > /home/desk/.config/tigervnc/xstartup \
 && chmod 755 /home/desk/.config/tigervnc/xstartup \
 && echo vnc-it-password | tigervncpasswd -f > /home/desk/.config/tigervnc/passwd \
 && chmod 600 /home/desk/.config/tigervnc/passwd \
 && chown -R desk:desk /home/desk \
 && ssh-keygen -A
COPY --chmod=755 entrypoint.sh /entrypoint.sh
ENTRYPOINT ["/entrypoint.sh"]
