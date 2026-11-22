#!/usr/bin/env bash
# Fetch the pinned everest-demo files (CSMS configuration, charger configuration) this stack uses, then bring the
# stack up, register the charge station and an RFID token, configure the charger for OCPP 2.0.1 Security Profile 1
# and start it. Container orchestration only; nothing here is part of the platform's code.
set -euo pipefail
cd "$(dirname "$0")"
PIN=686e370d6ed6460211b06e34a4cdf9438a22e81e   # everest-demo, 2025-12
STATION=${CHARGE_STATION_ID:-cp001}

if [ ! -d vendor/everest-demo ]; then
  mkdir -p vendor
  git clone --quiet https://github.com/EVerest/everest-demo.git vendor/everest-demo
  git -C vendor/everest-demo checkout --quiet "$PIN"
fi
chmod -R a+rwX vendor/everest-demo/maeve/config 2>/dev/null || true
export UID GID=$(id -g)

docker compose up -d --wait mqtt firestore manager gateway mqtt-server everest

echo "registering charge station $STATION (security profile 1) and an RFID token"
docker compose exec -T manager /usr/bin/curl -s "http://localhost:9410/api/v0/cs/$STATION" -H 'content-type: application/json' \
  -d '{"securityProfile": 0, "base64SHA256Password": "3oGi4B5I+Y9iEkYtL7xvuUxrvGOXM/X2LQrsCwf/knA="}'
docker compose exec -T manager /usr/bin/curl -s http://localhost:9410/api/v0/token -H 'content-type: application/json' \
  -d '{"countryCode":"GB","partyId":"TWK","type":"RFID","uid":"DEADBEEF","contractId":"GBTWK012345678V","issuer":"Thoughtworks","valid":true,"cacheMode":"ALWAYS"}'

docker cp vendor/everest-demo/manager/config-sil-ocpp201-pnc.yaml sdv-ocpp-everest-1:/ext/source/config/config-sil-ocpp201-pnc.yaml
docker cp vendor/everest-demo/manager/config-sil-ocpp201-pnc.yaml sdv-ocpp-everest-1:/tmp/config-sil-ocpp201-pnc.yaml
docker cp vendor/everest-demo/manager/cached_certs_correct_name_emaid.tar.gz sdv-ocpp-everest-1:/tmp/cached_certs_correct_name_emaid.tar.gz
docker cp vendor/everest-demo/manager/ocpp201-sp-config.sh sdv-ocpp-everest-1:/tmp/ocpp201-sp-config.sh
docker exec -e DEMO_VERSION=v2.0.1-sp1 -e CSMS_SP1_BASE=ws://gateway:9310/ws -e CHARGE_STATION_ID="$STATION" \
  sdv-ocpp-everest-1 /bin/bash /tmp/ocpp201-sp-config.sh
# ISO 15118 over TLS makes the simulated car pay with its Plug-and-Charge contract certificate, which in the demo's
# cached certificate bundle has expired ("Local contract validation result: Expired"), so authorisation never
# completes. With ISO TLS off the car uses external payment (EIM) and the RFID token registered above authorises.
docker exec sdv-ocpp-everest-1 sed -i 's/tls_active: true/tls_active: false/' /ext/source/config/config-sil-ocpp201-pnc.yaml
docker exec -d sdv-ocpp-everest-1 sh -c "sh /ext/build/run-scripts/run-sil-ocpp201-pnc.sh > /tmp/everest.log 2>&1"
echo "charger starting; MQTT for the bridge on 127.0.0.1:11883, CSMS manager API on 127.0.0.1:9410"
