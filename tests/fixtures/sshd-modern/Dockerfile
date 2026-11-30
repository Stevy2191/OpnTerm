FROM alpine:3.20
RUN apk add --no-cache openssh openssh-server-pam openssh-sftp-server linux-pam tmux \
 && adduser -D -s /bin/sh opnterm && echo 'opnterm:opnterm' | chpasswd \
 && ssh-keygen -A && mkdir -p /home/opnterm/.ssh
COPY keys/id_ed25519.pub /home/opnterm/.ssh/authorized_keys
RUN chown -R opnterm:opnterm /home/opnterm/.ssh && chmod 700 /home/opnterm/.ssh && chmod 600 /home/opnterm/.ssh/authorized_keys \
 && printf 'Port 2222\nPasswordAuthentication yes\nKbdInteractiveAuthentication yes\nPubkeyAuthentication yes\nUsePAM yes\n' >> /etc/ssh/sshd_config
EXPOSE 2222
CMD ["/usr/sbin/sshd.pam", "-D", "-e"]
