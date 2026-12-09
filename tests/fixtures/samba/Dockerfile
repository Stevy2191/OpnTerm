# An SMB server for backup destinations (#21). Test-only account: opnterm / opnterm.
FROM alpine:3.20
RUN apk add --no-cache samba \
 && adduser -D -H -s /sbin/nologin opnterm \
 && printf 'opnterm\nopnterm\n' | smbpasswd -a -s opnterm \
 && mkdir -p /srv/backups /srv/full \
 && chown opnterm /srv/backups /srv/full
COPY samba/smb.conf /etc/samba/smb.conf
EXPOSE 445
CMD ["smbd", "--foreground", "--no-process-group", "--debug-stdout"]
