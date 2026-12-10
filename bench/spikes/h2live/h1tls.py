#!/usr/bin/env python3
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0
"""HTTP/1.1 GET over TLS 1.3, counting inbound records and post-handshake TLS messages."""
import socket, ssl, struct, sys, time, json, collections
host, path, rng = sys.argv[1], sys.argv[2], sys.argv[3]
records = collections.Counter(); post = []; done = [False]; got = [0]; t0 = time.time()
def cb(conn, d, v, ct, mt, data):
    if d != "read": return
    if ct == 256 and len(data) == 5 and data[0] == 23: records[struct.unpack(">H", data[3:5])[0]] += 1
    elif ct == 22 and done[0]: post.append({"t": round(time.time()-t0,2), "type": {4:"NewSessionTicket",24:"KeyUpdate"}.get(data[0], data[0]), "bytes_before": got[0]})
ctx = ssl.create_default_context()
if not ctx.cert_store_stats()["x509_ca"]:
    ctx.load_verify_locations(cafile="/etc/ssl/cert.pem")  # python.org builds on macOS ship no CA store
ctx.minimum_version = ssl.TLSVersion.TLSv1_3
ctx._msg_callback = cb
s = ctx.wrap_socket(socket.create_connection((host, 443)), server_hostname=host); done[0] = True
info = {"cipher": s.cipher()[0], "version": s.version()}
s.sendall(f"GET {path} HTTP/1.1\r\nHost: {host}\r\nRange: bytes={rng}\r\nConnection: close\r\n\r\n".encode())
while True:
    c = s.recv(1 << 20)
    if not c: break
    got[0] += len(c)
print(json.dumps({"info": info, "seconds": round(time.time()-t0,1), "bytes": got[0], "tls_app_records": sum(records.values()),
  "records_top": records.most_common(6), "post_handshake": post[:50], "post_count": len(post)}, indent=1))
