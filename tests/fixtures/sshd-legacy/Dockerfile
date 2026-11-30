FROM alpine:3.12
# MaxStartups: see sshd-modern/Dockerfile.
RUN apk add --no-cache openssh \
 && adduser -D -s /bin/sh opnterm && echo 'opnterm:opnterm' | chpasswd \
 && ssh-keygen -A && { [ -f /etc/ssh/ssh_host_dsa_key ] || ssh-keygen -q -t dsa -N '' -f /etc/ssh/ssh_host_dsa_key; } \
 && printf '%s\n' \
  'Port 2223' \
  'PasswordAuthentication yes' \
  'KexAlgorithms +diffie-hellman-group1-sha1,diffie-hellman-group14-sha1' \
  'HostKeyAlgorithms +ssh-rsa,ssh-dss' \
  'HostKey /etc/ssh/ssh_host_rsa_key' \
  'HostKey /etc/ssh/ssh_host_ed25519_key' \
  'HostKey /etc/ssh/ssh_host_dsa_key' \
  'Ciphers +aes128-cbc,aes256-cbc,3des-cbc' \
  'MACs +hmac-sha1' \
  'MaxStartups 200' >> /etc/ssh/sshd_config
EXPOSE 2223
CMD ["/usr/sbin/sshd", "-D", "-e"]
