#!/usr/bin/env bash
# EVerest charger + MaEVe OCPP 2.0.1 CSMS, configured and started. Container orchestration only.
#   ./setup.sh                 Security Profile 1 (ws), ISO 15118-2 with external payment (RFID token)
#   PNC=1 ./setup.sh           ... with Plug and Charge (ISO TLS, fresh contract certificate)
#   SP=2 ./setup.sh            Security Profile 2 (wss + password);  SP=3: wss + client certificate
#   ISO20=1 ./setup.sh         ISO 15118-20 AC session instead (no OCPP in that EVerest configuration)
set -euo pipefail
cd "$(dirname "$0")"
PIN=686e370d6ed6460211b06e34a4cdf9438a22e81e   # everest-demo, 2025-12
STATION=${CHARGE_STATION_ID:-cp001}
SP=${SP:-1}
PNC=${PNC:-0}
DEMO=vendor/everest-demo

if [ ! -d "$DEMO" ]; then
  mkdir -p vendor
  git clone --quiet https://github.com/EVerest/everest-demo.git "$DEMO"
  git -C "$DEMO" checkout --quiet "$PIN"
fi
export UID GID=$(id -g)
FILES=(-f docker-compose.yml)

if [ "$SP" != "1" ]; then
  echo "Security Profile $SP: CSMS certificates from the demo bundle (valid to 2034), local MO root for contracts"
  ( cd "$DEMO/maeve"
    tar xf ../manager/cached_certs_correct_name_emaid.tar.gz
    cat dist/etc/everest/certs/client/csms/CSMS_LEAF.pem dist/etc/everest/certs/ca/csms/CPO_SUB_CA2.pem \
        dist/etc/everest/certs/ca/csms/CPO_SUB_CA1.pem > config/certificates/csms.pem
    cat dist/etc/everest/certs/ca/csms/CPO_SUB_CA2.pem dist/etc/everest/certs/ca/csms/CPO_SUB_CA1.pem > config/certificates/trust.pem
    cp dist/etc/everest/certs/client/csms/CSMS_LEAF.key config/certificates/csms.key
    cp dist/etc/everest/certs/ca/v2g/V2G_ROOT_CA.pem config/certificates/root-V2G-cert.pem
    cp dist/etc/everest/certs/ca/mo/MO_ROOT_CA.pem config/certificates/root-MO-cert.pem
    git apply --check maeve-csms-local-mo-root.patch 2>/dev/null && git apply maeve-csms-local-mo-root.patch || true
    openssl verify -CAfile config/certificates/root-V2G-cert.pem -untrusted config/certificates/trust.pem config/certificates/csms.pem )
  FILES+=(-f docker-compose.sp23.yml)
fi
chmod -R a+rwX "$DEMO/maeve/config" 2>/dev/null || true

docker compose "${FILES[@]}" up -d --wait mqtt firestore manager gateway mqtt-server everest

echo "registering charge station $STATION (Security Profile $SP) and an RFID token"
case "$SP" in
  1|2) BODY='{"securityProfile": '$((SP-1))', "base64SHA256Password": "3oGi4B5I+Y9iEkYtL7xvuUxrvGOXM/X2LQrsCwf/knA="}' ;;
  3)   BODY='{"securityProfile": 2}' ;;
esac
docker compose exec -T manager /usr/bin/curl -s "http://localhost:9410/api/v0/cs/$STATION" -H 'content-type: application/json' -d "$BODY"
docker compose exec -T manager /usr/bin/curl -s http://localhost:9410/api/v0/token -H 'content-type: application/json' \
  -d '{"countryCode":"GB","partyId":"TWK","type":"RFID","uid":"DEADBEEF","contractId":"GBTWK012345678V","issuer":"Thoughtworks","valid":true,"cacheMode":"ALWAYS"}'

E=sdv-ocpp-everest-1
docker cp "$DEMO/manager/config-sil-ocpp201-pnc.yaml" $E:/ext/source/config/config-sil-ocpp201-pnc.yaml
docker cp "$DEMO/manager/config-sil-ocpp201-pnc.yaml" $E:/tmp/config-sil-ocpp201-pnc.yaml
docker cp "$DEMO/manager/cached_certs_correct_name_emaid.tar.gz" $E:/tmp/cached_certs_correct_name_emaid.tar.gz
docker cp "$DEMO/manager/ocpp201-sp-config.sh" $E:/tmp/ocpp201-sp-config.sh
# The charger reaches the CSMS by service name for SP1 and as host.docker.internal (its certificate's name) for SP2/3.
docker exec -e DEMO_VERSION="v2.0.1-sp$SP" -e CSMS_SP1_BASE=ws://gateway:9310/ws \
  -e CSMS_SP2_BASE=wss://host.docker.internal:9311/ws -e CSMS_SP3_BASE=wss://host.docker.internal:9311/ws \
  -e CHARGE_STATION_ID="$STATION" $E /bin/bash /tmp/ocpp201-sp-config.sh

if [ "$PNC" = "1" ]; then
  # Plug and Charge: ISO 15118 over TLS, the car pays with its contract certificate. The demo's bundled contract
  # certificate has expired ("Local contract validation result: Expired"); generate a fresh ISO 15118-2 PKI with Josev's
  # generator, keeping the CSMS-side chain from the bundle when SP2/3 needs it.
  echo "Plug and Charge: generating a fresh ISO 15118-2 PKI inside the charger container"
  docker exec $E sh -c 'set -e; rm -rf /tmp/pki
    cp -r /ext/dist/libexec/everest/3rd_party/josev/iso15118/shared/pki /tmp/pki; cd /tmp/pki
    # The sample eMAID fails the ISO 15118 check-digit rule the CSMS enforces; use one with a valid check digit.
    sed -i "s/UKSWI123456791A/UKSWI1234567915/" configs/contractLeafCert.cnf
    sh create_certs.sh -v iso-2 > create.log 2>&1
    test -s iso15118_2/certs/client/mo/MO_LEAF.pem || { cat create.log; exit 1; }
    for d in ca/mo ca/oem ca/v2g ca/cso ca/cps client/mo client/oem client/cso client/cps client/v2g; do
      mkdir -p /ext/dist/etc/everest/certs/$d; cp -r iso15118_2/certs/$d/. /ext/dist/etc/everest/certs/$d/; done
    if [ ! -s /ext/dist/etc/everest/certs/ca/csms/CSMS_ROOT_CA.pem ]; then
      mkdir -p /ext/dist/etc/everest/certs/ca/csms
      cp iso15118_2/certs/ca/csms/* /ext/dist/etc/everest/certs/ca/csms/
      cp /ext/dist/etc/everest/certs/ca/v2g/V2G_ROOT_CA.pem /ext/dist/etc/everest/certs/ca/csms/CSMS_ROOT_CA.pem
    fi
    echo "contract certificate:"; openssl x509 -in /ext/dist/etc/everest/certs/client/mo/MO_LEAF.pem -noout -subject -enddate'
  # The CSMS validates contracts against the MO root; give it the fresh one.
  docker cp $E:/ext/dist/etc/everest/certs/ca/mo/MO_ROOT_CA.pem "$DEMO/maeve/config/certificates/root-MO-cert.pem"
  [ "$SP" != "1" ] && docker compose "${FILES[@]}" restart manager && docker compose "${FILES[@]}" up -d --wait manager gateway
  echo "registering the contract (eMAID UKSWI1234567915) at the CSMS"
  docker compose exec -T manager /usr/bin/curl -s http://localhost:9410/api/v0/token -H 'content-type: application/json' \
    -d '{"countryCode":"UK","partyId":"SWI","contractId":"UKSWI1234567915","uid":"UKSWI1234567915","issuer":"SDV Lab","valid":true,"cacheMode":"ALWAYS"}'
else
  # External payment (EIM): with ISO TLS off the car does not offer its contract certificate, and the RFID token
  # registered above authorises over OCPP.
  docker exec $E sed -i 's/tls_active: true/tls_active: false/' /ext/source/config/config-sil-ocpp201-pnc.yaml
fi
if [ "${ISO20:-0}" = "1" ]; then
  # ISO 15118-20 AC (TLS 1.3, vehicle certificates). EVerest's -20 configuration has no OCPP module, so the CSMS is idle.
  echo "ISO 15118-20: generating an ISO 15118-20 PKI and starting the -20 AC configuration"
  docker exec $E sh -c 'set -e; rm -rf /tmp/pki20; cp -r /ext/dist/libexec/everest/3rd_party/josev/iso15118/shared/pki /tmp/pki20; cd /tmp/pki20
    sh create_certs.sh -v iso-20 > create.log 2>&1; test -s iso15118_20/certs/client/vehicle/VEHICLE_LEAF.pem
    cp -r iso15118_20/certs/* /ext/dist/etc/everest/certs/'
  docker exec -d $E sh -c "sh /ext/build/run-scripts/run-sil-ac-d20.sh > /tmp/everest.log 2>&1"
else
  docker exec -d $E sh -c "sh /ext/build/run-scripts/run-sil-ocpp201-pnc.sh > /tmp/everest.log 2>&1"
fi
echo "charger starting (SP$SP, PNC=$PNC, ISO20=${ISO20:-0}); MQTT for the bridge on 127.0.0.1:11883, CSMS manager API on 127.0.0.1:9410"
