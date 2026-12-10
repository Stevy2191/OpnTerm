FROM alpine:3.20
RUN apk add --no-cache openssh openssh-server-pam openssh-sftp-server linux-pam tmux zip \
 && adduser -D -s /bin/sh opnterm && echo 'opnterm:opnterm' | chpasswd \
 && ssh-keygen -A && mkdir -p /home/opnterm/.ssh
COPY keys/id_ed25519.pub /home/opnterm/.ssh/authorized_keys
# AllowTcpForwarding: Alpine's sshd_config turns it off; the port forwarding
# tests need it (sshd uses the first value it reads, so edit that line).
# MaxStartups: the tests open many connections at once, and sshd's default
# (10:30:100) randomly drops new ones once 10 are still signing in, which
# made tests fail with "disconnected" at random.
RUN chown -R opnterm:opnterm /home/opnterm/.ssh && chmod 700 /home/opnterm/.ssh && chmod 600 /home/opnterm/.ssh/authorized_keys \
 && sed -i 's/^AllowTcpForwarding no$/AllowTcpForwarding yes/' /etc/ssh/sshd_config \
 && printf 'Port 2222\nPasswordAuthentication yes\nKbdInteractiveAuthentication yes\nPubkeyAuthentication yes\nUsePAM yes\nMaxStartups 200\n' >> /etc/ssh/sshd_config
# A pretend systemd and sudo for the Services browser test (#107), only when
# built with FAKE_SYSTEMD=1 (the services-box fixture).
ARG FAKE_SYSTEMD=
COPY fake-systemd/ /opt/fake-systemd/
RUN if [ -n "$FAKE_SYSTEMD" ]; then sh /opt/fake-systemd/install.sh; fi
# A pretend docker and sudo for the Docker browser test (#106), only when
# built with FAKE_DOCKER=1 (the docker-box fixture).
ARG FAKE_DOCKER=
COPY fake-docker/ /opt/fake-docker/
RUN if [ -n "$FAKE_DOCKER" ]; then sh /opt/fake-docker/install.sh; fi
EXPOSE 2222
CMD ["/usr/sbin/sshd.pam", "-D", "-e"]
