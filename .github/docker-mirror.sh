#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Docker Hub images through Google's public mirror (mirror.gcr.io), so a
# job does not depend on Docker Hub's token service: anonymous pulls from
# shared runners get refused there ("429 Too Many Requests", "401
# Unauthorized") when it limits or has an incident. An image the mirror
# does not hold still comes from Docker Hub. Run before the job's first
# docker command: it restarts the daemon.
set -euo pipefail
f=/etc/docker/daemon.json
cur='{}'
if sudo test -s "$f"; then cur="$(sudo cat "$f")"; fi
printf '%s' "$cur" | jq '."registry-mirrors" = ["https://mirror.gcr.io"]' | sudo tee "$f" >/dev/null
sudo systemctl restart docker
docker info --format 'registry mirrors: {{.RegistryConfig.Mirrors}}'
