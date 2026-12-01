# longshore-cached

The S3 cache of [`longshore_cache`](../longshore_cache) as a program: one
thread a core, each pinned if told to, each with its own backend
(`io_uring` on Linux, `kqueue` on macOS, `epoll` when told to be portable),
its own cache, its own slice of memory and of each drive, and its own stores
of the origins. With more than one core, or other nodes, each core is a
shard: it owns the keys rendezvous hashing gives it, and relays the others to
their owner, over a Unix-domain socket within the node and over TCP to
another node. One more thread learns the cluster.

```text
longshore-cached /etc/longshore/cached.conf
```

## The file

One file holds the program's lines, `cached.<name> = <value>`, and the
cache's settings (`longshore_cache::settings`: every other line, and
`LONGSHORE_CACHE_<NAME>` variables over them). `#` starts a comment.

```text
cached.name = cache-0                 # the node, as the cluster knows it
cached.cores = 4                      # one shard a core
cached.pin = 0                        # core k's thread on CPU 0 + k
cached.listen = 0.0.0.0:9000          # the port the node's cores share
cached.port = 9100                    # core k's own port is 9100 + k
cached.unix_dir = /run/longshore      # each core's Unix-domain socket
cached.cluster_name = cache.cache.svc.cluster.local   # or cached.nodes = a:9000, b:9000
cached.origin.0.bucket = data
cached.origin.0.host = s3.us-east-1.amazonaws.com
cached.origin.0.region = us-east-1
cached.drives = /mnt/nvme0, /mnt/nvme1
store.memory_chunks = 8192
store.disk_chunks = 1048576
store.drives = 2
store.log = true
store.save = true
```

| name | default | what it sets |
|---|---|---|
| `cached.name` | `node` | the node's name in the cluster's map |
| `cached.cores` | 1 | shards, 1 to 64 |
| `cached.pin` | `none` | the CPU core 0's thread is pinned to; core k's is that plus k (Linux) |
| `cached.listen` | `0.0.0.0:9000` | the port the node's cores share (`SO_REUSEPORT`) |
| `cached.port` | 9100 | core 0's own port; core k's is that plus k |
| `cached.bind` | `0.0.0.0` | the address each core's own port is bound at |
| `cached.unix_dir` | none | the directory of the cores' sockets, `longshore-<core>.sock`; without it, cores of one node relay over loopback TCP |
| `cached.portable` | false | `epoll` rather than `io_uring` on Linux |
| `cached.stop_timeout` | 20s | how long a stop may take, the memory tier's save among it |
| `cached.leave_wait` | `cluster_every + cluster_round` in a cluster, 0 alone | how long a node told to stop stays, announced as leaving |
| `cached.nodes` | none | the nodes of the cluster, each a shared port |
| `cached.cluster_name` | none | a name whose records are the nodes (a Kubernetes headless service) |
| `cached.cluster_port` | `cached.listen`'s port | the port the name's nodes share |
| `cached.nameservers` | `/etc/resolv.conf`'s | who resolves the cluster's name and the origins' |
| `cached.cluster_every`, `cached.cluster_round` | 5s, 1s | how often the nodes are asked for their shards, and how long a round may take |
| `cached.region` | `us-east-1` | the region clients sign their requests for |
| `cached.keys_file` | none | the key table clients are verified with; without it every request is trusted |
| `cached.modes_file` | none | the modes of the prefixes; without it every key is `immutable` |
| `cached.tls_cert`, `cached.tls_key` | none | PEM files the cache serves TLS with (`serve.tls = true`) |
| `cached.drives` | none | a directory on each drive of the disk tier, as many as `store.drives` |
| `cached.origin.<n>.bucket` | | the bucket, as clients name it and as the store knows it |
| `cached.origin.<n>.host` | | the store's host; `<bucket>.<host>` is asked unless `path_style` |
| `cached.origin.<n>.region` | | the region requests to it are signed for |
| `cached.origin.<n>.port` | 443, or 80 without TLS | its port |
| `cached.origin.<n>.tls` | true | ask it over TLS |
| `cached.origin.<n>.path_style` | false | the bucket in the path, not the host |
| `cached.origin.<n>.address` | resolved | its address, if it is not to be resolved |

The origins are asked with `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and,
for temporary keys, `AWS_SESSION_TOKEN`. `origins.count` is the number of
origins given unless the settings say it themselves.

## Starting and stopping

A shard opens its disk tier and waits for it before it listens: what a stop
before saved is then on disk, and comes back to memory as the shard serves.
`SIGTERM` or `SIGINT` announces the node as leaving (the other nodes move its
keys away at their next round, and its own shards relay them there), waits
`cached.leave_wait`, then stops every shard: no new connection is taken,
every answer under way is sent, and with `store.save` the memory tier is
saved to the disk tier, all within `cached.stop_timeout`. A second signal
stops at once. Each shard says what it did as it stops. A shard whose
backend fails ends alone; the others serve on, and the keys it owned are
answered 503 at once while the node runs without it.

Not yet: relays between nodes of a cache that serves TLS. Such a cache never
sends a client's request on in the clear, and answers a request for a key
another node owns 503.
