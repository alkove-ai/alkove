#!/bin/sh
# every published package carries the root Apache-2.0 LICENSE and an Alkove NOTICE (a template once left MIT in react-native and flutter)
set -eu
cd "$(dirname "$0")/.."
bad=0
for d in packages/alkove python react-native react-native/livekit flutter integrations/esphome integrations/livekit integrations/pipecat integrations/wyoming; do
  cmp -s LICENSE "$d/LICENSE" || { echo "$d/LICENSE is not the root LICENSE"; bad=1; }
  [ "$(head -2 "$d/NOTICE" 2>/dev/null)" = "$(head -2 NOTICE)" ] || { echo "$d/NOTICE missing or not Alkove's"; bad=1; }
done
exit $bad
