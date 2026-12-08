#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Sets up the pretend docker and a real sudo (password "opnterm") in the
# docker-box fixture, for the Docker browser test (#106).
set -e
apk add --no-cache sudo
echo 'opnterm ALL=(ALL) ALL' >/etc/sudoers.d/opnterm
chmod 440 /etc/sudoers.d/opnterm
install -m 755 /opt/fake-docker/docker /usr/bin/docker
S=/var/lib/fake-docker
mkdir -p "$S/c" "$S/logs" /srv/shop
echo 'services: {}' >/srv/shop/compose.yml
echo running >"$S/c/shop-web-1"
echo running >"$S/c/shop-db-1"
echo "exited 1" >"$S/c/worker"
for n in shop-web-1 shop-db-1 worker; do
  for i in 1 2 3; do
    echo "2026-12-08T10:00:0${i}.000000000Z $n line $i" >>"$S/logs/$n"
  done
done
echo "2026-12-08T10:00:09.000000000Z worker: out of memory, giving up" >>"$S/logs/worker"
cat >"$S/images" <<'J'
{"CreatedSince":"3 weeks ago","ID":"5e1698098732","Repository":"nginx","Size":"192MB","Tag":"1.27"}
{"CreatedSince":"3 weeks ago","ID":"6f2a1b2c3d4e","Repository":"postgres","Size":"438MB","Tag":"16"}
{"CreatedSince":"2 months ago","ID":"91ef0af61f39","Repository":"alpine","Size":"7.8MB","Tag":"3.20"}
{"CreatedSince":"1 year ago","ID":"0123456789ab","Repository":"old-tool","Size":"5.3MB","Tag":"1.0"}
J
cat >"$S/volumes" <<'J'
{"Driver":"local","Name":"shop_db"}
{"Driver":"local","Name":"shop_static"}
{"Driver":"local","Name":"old_cache"}
J
