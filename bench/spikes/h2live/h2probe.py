#!/usr/bin/env python3
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0
"""Minimal HTTP/2-over-TLS probe: records server frames, TLS record sizes and
post-handshake TLS messages (KeyUpdate, NewSessionTicket).

usage: python3 -I h2probe.py HOST PATH [--grpc BUCKET OBJECT] [--token FILE]
       [--window N] [--slow BYTES_PER_SEC] [--limit BYTES] [--range A-B]
Writes a JSON summary to stdout.
"""
import json, socket, ssl, struct, sys, time, collections

args = sys.argv[1:]
host, path = args[0], args[1]
opt = {}
i = 2
while i < len(args):
    k = args[i]
    if k == "--grpc":
        opt["grpc"] = (args[i + 1], args[i + 2]); i += 3
    else:
        opt[k[2:]] = args[i + 1]; i += 2
window = int(opt.get("window", 2**31 - 1))
slow = int(opt.get("slow", 0))
limit = int(opt.get("limit", 0))

records = collections.Counter()      # inbound application-data record lengths
hs_post = []                          # post-handshake handshake messages
handshake_done = [False]
HS_NAMES = {4: "NewSessionTicket", 24: "KeyUpdate", 5: "EndOfEarlyData"}


def msg_cb(conn, direction, version, content_type, msg_type, data):
    # direction 'read' = from server
    if direction != "read":
        return
    if content_type == 256 and len(data) == 5:  # TLS record header
        if data[0] == 23:
            records[struct.unpack(">H", data[3:5])[0]] += 1
    elif content_type == 22 and handshake_done[0]:
        hs_post.append({"t": round(time.time() - t0, 3), "type": HS_NAMES.get(data[0], data[0]),
                        "len": len(data), "bytes_before": got[0]})


ctx = ssl.create_default_context()
if not ctx.cert_store_stats()["x509_ca"]:
    ctx.load_verify_locations(cafile="/etc/ssl/cert.pem")  # python.org builds on macOS ship no CA store
ctx.set_alpn_protocols(["h2"])
ctx.minimum_version = ssl.TLSVersion.TLSv1_3
ctx._msg_callback = msg_cb
t0 = time.time()
got = [0]
raw = socket.create_connection((host, 443))
s = ctx.wrap_socket(raw, server_hostname=host)
handshake_done[0] = True
info = {"alpn": s.selected_alpn_protocol(), "cipher": s.cipher()[0], "version": s.version()}


def frame(t, flags, sid, payload=b""):
    return struct.pack(">I", len(payload))[1:] + bytes([t, flags]) + struct.pack(">I", sid) + payload


def lit(name_idx, value):  # literal without indexing, indexed name
    v = value.encode()
    assert name_idx < 15 and len(v) < 127
    return bytes([name_idx]) + bytes([len(v)]) + v


def hint(n, prefix=7):
    lim = (1 << prefix) - 1
    if n < lim: return bytes([n])
    out = [lim]; n -= lim
    while n >= 128: out.append((n & 127) | 128); n >>= 7
    return bytes(out + [n])


def lit_new(name, value):
    n, v = name.encode(), value.encode()
    return b"\x00" + hint(len(n)) + n + hint(len(v)) + v


settings = struct.pack(">HI", 2, 0) + struct.pack(">HI", 4, window)
out = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n" + frame(4, 0, 0, settings)
if window > 65535:
    out += frame(8, 0, 0, struct.pack(">I", window - 65535))
if "grpc" in opt:
    bucket, obj = opt["grpc"]
    b = ("projects/_/buckets/" + bucket).encode(); o = obj.encode()
    msg = b"\x0a" + bytes([len(b)]) + b + b"\x12" + bytes([len(o)]) + o
    if limit:
        # read_limit = field 5, varint
        v, enc = limit, b""
        while True:
            c = v & 0x7F; v >>= 7
            enc += bytes([c | (0x80 if v else 0)])
            if not v: break
        msg += b"\x28" + enc
    body = b"\x00" + struct.pack(">I", len(msg)) + msg
    hb = (b"\x83" + b"\x87" + lit(4, "/google.storage.v2.Storage/ReadObject") + lit(1, host)
          + lit_new("content-type", "application/grpc") + lit_new("te", "trailers")
          + lit_new("x-goog-request-params", "bucket=projects/_/buckets/" + bucket))
    if "token" in opt:
        hb += lit_new("authorization", "Bearer " + open(opt["token"]).read().strip())
    out += frame(1, 4, 1, hb) + frame(0, 1, 1, body)
else:
    hb = b"\x82" + b"\x87" + lit(4, path) + lit(1, host)
    if "range" in opt:
        hb += lit_new("range", "bytes=" + opt["range"])
    out += frame(1, 5, 1, hb)
s.sendall(out)

buf = b""
frames = collections.Counter()
data_len = collections.Counter()
small_seq = []
timeline = []  # (t, kind, len) for every frame that is not a full 16384 DATA
events = []
pending_credit = 0
done = False
grpc_status = None
headers_frames = 0
while not done:
    if slow:
        time.sleep(0.05)
    chunk = s.recv(65536 if not slow else max(1, slow // 20))
    if not chunk:
        events.append("eof"); break
    buf += chunk
    while len(buf) >= 9:
        ln = int.from_bytes(buf[:3], "big"); t, fl = buf[3], buf[4]
        sid = struct.unpack(">I", buf[5:9])[0] & 0x7FFFFFFF
        if len(buf) < 9 + ln: break
        p = buf[9:9 + ln]; buf = buf[9 + ln:]
        name = {0: "DATA", 1: "HEADERS", 3: "RST_STREAM", 4: "SETTINGS", 6: "PING", 7: "GOAWAY", 8: "WINDOW_UPDATE", 9: "CONTINUATION"}.get(t, t)
        frames[(name, "ack" if (t in (4, 6) and fl & 1) else "")] += 1
        if not (t == 0 and ln >= 16384):
            timeline.append((time.time() - t0, name, ln))
        if t == 4 and not fl & 1:
            events.append({"settings": [struct.unpack(">HI", p[k:k + 6]) for k in range(0, ln, 6)]})
            s.sendall(frame(4, 1, 0))
        elif t == 6 and not fl & 1:
            events.append({"t": round(time.time() - t0, 3), "ping": p.hex()})
            s.sendall(frame(6, 1, 0, p))
        elif t == 8:
            if len(events) < 40:
                events.append({"window_update": (sid, struct.unpack(">I", p)[0])})
        elif t in (7, 3):
            events.append({name: p[:64].hex()}); done = t == 7
        elif t == 1:
            headers_frames += 1
            if fl & 1: done = True
        elif t == 0:
            pad = p[0] if fl & 8 else None
            data_len[ln] += 1
            if fl & 8: frames[("DATA", "padded")] += 1
            if ln < 1024 and len(small_seq) < 200: small_seq.append(ln)
            got[0] += ln
            pending_credit += ln
            if pending_credit >= min(1 << 20, window // 2):
                s.sendall(frame(8, 0, 0, struct.pack(">I", pending_credit)) + frame(8, 0, 1, struct.pack(">I", pending_credit)))
                pending_credit = 0
            if fl & 1: done = True
s.close()


def peaks():
    out = {}
    for label, pred in [("data_lt_1024", lambda k, l: k == "DATA" and l < 1024),
                        ("data_lt_4096", lambda k, l: k == "DATA" and l < 4096),
                        ("data_lt_16384", lambda k, l: k == "DATA" and l < 16384),
                        ("non_data", lambda k, l: k != "DATA")]:
        ts = [t for t, k, l in timeline if pred(k, l)]
        for w in (0.1, 1.0, 10.0):
            best, j = 0, 0
            for i in range(len(ts)):
                while ts[i] - ts[j] > w: j += 1
                best = max(best, i - j + 1)
            out[f"{label}/{w}s"] = best
        out[f"{label}/total"] = len(ts)
    return out


print(json.dumps({
    "info": info, "seconds": round(time.time() - t0, 1), "data_bytes": got[0],
    "frames": {f"{k[0]}{'/' + k[1] if k[1] else ''}": v for k, v in frames.items()},
    "data_frame_lengths_top": data_len.most_common(12),
    "data_frames_under_1024": sum(v for k, v in data_len.items() if k < 1024),
    "data_frames_under_16384": sum(v for k, v in data_len.items() if k < 16384),
    "small_seq_first": small_seq[:60],
    "tls_app_record_lengths_top": records.most_common(10),
    "tls_app_records": sum(records.values()),
    "tls_records_over_16k_plus_256": sum(v for k, v in records.items() if k > 16384 + 256),
    "post_handshake_tls": hs_post[:50], "post_handshake_tls_count": len(hs_post),
    "events": events[:60],
    "peaks": peaks(),
}, default=str, indent=1))
