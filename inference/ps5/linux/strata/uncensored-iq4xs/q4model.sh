#!/bin/bash
# Which model the PS5's qwen4 service runs (one at a time: both need most of the RAM).
#   q4model                show the active model and the choices
#   q4model default        ISTA-DASLab Qwen4-35B-A3B GSQ-RCO IQ3_XXS   (q4-default.json)
#   q4model uncensored     AtomicChat Qwen4-35B-A3B-Uncensored IQ4_XS   (q4-uncensored.json)
# It points q4-active.json at the config and restarts the service (the drop-in
# /etc/systemd/system/qwen4.service.d/active-model.conf sets QWEN4_CONFIG to q4-active.json, also at boot).
set -u
P=/data/build/q4/ps5
ACTIVE=$P/q4-active.json
declare -A CFG=([default]=q4-default.json [uncensored]=q4-uncensored.json)

now=$(readlink "$ACTIVE" 2>/dev/null || echo "?")
if [ $# -eq 0 ]; then
  echo "active: $now ($(curl -s -m 3 http://127.0.0.1:8095/v1/models | grep -o '"id": *"[^"]*"' | head -1))"
  echo "choices: ${!CFG[*]}"
  exit 0
fi
want=${CFG[$1]:-}
[ -n "$want" ] || { echo "unknown model '$1'; choices: ${!CFG[*]}"; exit 2; }
[ -f "$P/$want" ] || { echo "no $P/$want"; exit 1; }
ln -sfn "$want" "$ACTIVE"
echo "switching to $1 ($want): restarting qwen4 (about a minute)"
sudo systemctl restart qwen4
for i in $(seq 1 60); do
  id=$(curl -s -m 3 http://127.0.0.1:8095/v1/models | grep -o '"id": *"[^"]*"' | head -1)
  [ -n "$id" ] && { echo "ready: $id"; exit 0; }
  sleep 3
done
echo "not answering yet; see: systemctl status qwen4, $P/q4serve.sh log"
exit 1
