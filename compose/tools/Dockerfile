# Validation tools kept as an image (nothing installed on the host):
#   tshark (Wireshark CLI) for PCAP-NG, asammdf for MDF4.
#   docker build -t sdv-tools compose/tools
#   docker run --rm -v $PWD:/d sdv-tools tshark -r /d/file.pcapng
#   docker run --rm -v $PWD:/d sdv-tools python3 -c "from asammdf import MDF; print(MDF('/d/file.mf4').channels_db.keys())"
FROM python:3.12-slim
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends tshark \
 && rm -rf /var/lib/apt/lists/* \
 && pip install --no-cache-dir asammdf
WORKDIR /d
