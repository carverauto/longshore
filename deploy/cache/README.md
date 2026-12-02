# A longshore cache on Kubernetes

Three nodes of `longshore-cached` in front of one RustFS, found by each
other through a headless service: scaling the StatefulSet up or down
changes the cluster, and nothing is reconfigured.

```sh
docker build -f deploy/cache/Dockerfile -t longshore-cached:dev .
kubectl apply -f deploy/cache/origin.yaml
kubectl apply -f deploy/cache/cache.yaml
kubectl scale statefulset cache --replicas=5   # each node finds the new ones at its next round
kubectl scale statefulset cache --replicas=2   # the removed ones announce they are leaving first
```

What it shows:

- **Membership is the service's name.** Each node resolves
  `cache.default.svc.cluster.local` every `cached.cluster_every` and asks
  each address for its shards (`GET /?x-longshore-shards`); an address that
  does not answer yet is left out, so a pod that is starting serves nothing
  it does not own. A pod is in the records once it listens, which is
  once its disk tier is ready.
- **A pod stopped leaves first.** On `SIGTERM` a node marks itself leaving
  in what it tells the others, and Kubernetes takes it out of the
  name's records; it waits `cached.leave_wait` (above `cluster_every +
  cluster_round` and the records' 5 s lifetime) for the other nodes to
  move its keys away and for clients to stop coming, then
  stops: every answer under way is sent and, with `store.save`, its memory
  tier is saved to its volume. `terminationGracePeriodSeconds` is above the
  wait and `cached.stop_timeout` together.
- **A pod comes back warm.** Each pod's disk tier is on a volume of its
  own (`volumeClaimTemplates`), which outlasts the pod: a node restarted on
  it takes its log back and serves what it saved, from disk at once and
  from memory as the save is brought back.

On Linux the program uses `io_uring`. A pod run under the runtime's default
seccomp profile may be refused it; give it the profile in
`deploy/seccomp/`, or `cached.portable = true` for `epoll`.

The results of a run, scaled up and down under load and rolled with the
save on, are recorded in `bench/results/`.
