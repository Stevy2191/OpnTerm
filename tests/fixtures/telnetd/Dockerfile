FROM alpine:3.20
RUN apk add --no-cache busybox-extras \
 && adduser -D -s /bin/sh opnterm && echo 'opnterm:opnterm' | chpasswd
EXPOSE 2323
CMD ["busybox-extras", "telnetd", "-F", "-p", "2323", "-l", "/bin/login"]
