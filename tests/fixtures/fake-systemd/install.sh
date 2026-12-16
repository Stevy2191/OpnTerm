#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Sets up the pretend systemd and a real sudo (password "opnterm") in the
# services-box fixture, for the Services browser test (#107).
set -e
apk add --no-cache sudo
echo 'opnterm ALL=(ALL) ALL' >/etc/sudoers.d/opnterm
chmod 440 /etc/sudoers.d/opnterm
install -m 755 /opt/fake-systemd/systemctl /usr/bin/systemctl
install -m 755 /opt/fake-systemd/journalctl /usr/bin/journalctl
install -m 755 /opt/fake-systemd/crontab /usr/bin/crontab
S=/var/lib/fake-systemd
mkdir -p "$S"
unit() {
  echo "$2" >"$S/$1.desc"
  echo "$3" >"$S/$1.active"
  echo "$4" >"$S/$1.boot"
}
unit web.service "Web server" running enabled
unit backup.service "Nightly backup" failed enabled
unit cron.service "Periodic jobs" running enabled
unit idle.service "Idle worker" inactive disabled
for u in web backup cron; do
  echo "2026-12-08T10:00:00+0000 box $u[100]: started" >>"$S/journal"
done
echo "2026-12-08T10:05:00+0000 box backup[101]: disk full, giving up" >>"$S/journal"
