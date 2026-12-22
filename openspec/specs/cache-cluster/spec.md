# cache-cluster Specification

## Purpose
A cache of several nodes, each of several shards (`longshore_s3_cache`):
rendezvous ownership of each key over (node, core), membership from a list
or a DNS name, requests relayed to the owner, the program
`longshore-cached`, and the longshore client's routing to owners.
> **Addendum, 2026-12-22:** it was decided to remove the experimental S3
> cache (carverauto/longshore#105, change `remove-s3-cache`). It was buggy
> and never used. The code is gone; this specification is kept for history
> only and describes nothing in the repository.

## Requirements
### Requirement: A shard is a core
The system SHALL run, in the program `longshore-cached`, one thread for each configured core, each with its own backend, connections, memory chunks, regions of the drives, index and stores, sharing no data of the request path with another, and with no lock on that path.

#### Scenario: Cores do not wait for each other
- **WHEN** one shard is busy filling and evicting
- **THEN** hits on another shard take no lock and wait for nothing the first holds

#### Scenario: One shard's backend fails
- **WHEN** one shard's ring fails
- **THEN** that shard stops serving and its connections close, and the other shards carry on

### Requirement: One owner for each key
The system SHALL assign each (origin, key) to exactly one shard of the cluster, a shard being a core of a node, by rendezvous hashing over the membership, so that the same key is owned by the same shard whichever node computes it.

#### Scenario: Every node agrees
- **WHEN** two nodes with the same membership compute the owner of a key
- **THEN** they name the same shard

#### Scenario: A node leaves
- **WHEN** a node is removed from the membership
- **THEN** only the keys that node's shards owned get new owners

### Requirement: Any shard answers correctly
The system SHALL let a client send any request to any shard: a shard that does not own the key relays the request to the owner over a connection of its own and passes the answer on, so that an S3 client that knows nothing of shards reads through the cache correctly.

#### Scenario: A request at the wrong shard
- **WHEN** a GET reaches a shard that does not own its key
- **THEN** the client receives what the owner would have answered, and the block is cached at the owner only

#### Scenario: On the same node
- **WHEN** the owner is another core of the same node
- **THEN** the relay goes over a Unix-domain socket

#### Scenario: Relays are counted
- **WHEN** requests are relayed
- **THEN** a counter says how many, so that a client that does not route shows

### Requirement: A way straight to the owner
The system SHALL give each shard an address of its own beside the shared one, and publish the membership with each shard's address, so that a client that computes the owner connects to it and its request is not relayed.

#### Scenario: A routed request
- **WHEN** a client sends a GET to the address of the shard that owns its key
- **THEN** it is served there with no relay

#### Scenario: The map is asked for
- **WHEN** an authorised client asks a shard for the membership
- **THEN** it receives every shard's address and the membership's version

### Requirement: Membership from a list or a name
The system SHALL take the membership either from a list in its configuration or from a DNS name whose A and AAAA records are the nodes (a Kubernetes headless service), reread or resolve it on a schedule the cache sets whatever the records' lifetimes say, learn each node's shards from the node itself, and on a change move ownership without transferring cached bytes between nodes.

#### Scenario: A node is added
- **WHEN** a node is added to the list
- **THEN** each node adopts the new membership at its next reread, and the keys the new node now owns are filled there from the origin

#### Scenario: Scaled up by its orchestrator
- **WHEN** the membership is a headless service's name and a replica is added
- **THEN** each node finds the new address at its next resolution, asks it for its shards, and adopts the new membership with no change to any configuration

#### Scenario: Scaled down
- **WHEN** a replica is removed and its address leaves the name's records
- **THEN** its keys get new owners at each node's next resolution, and until then requests for them are answered 503 at once, which clients retry or take to the origin

#### Scenario: A node not ready
- **WHEN** an address is in the records but does not answer the request for its shards
- **THEN** it is left out of the membership until it does

#### Scenario: The name cannot be resolved
- **WHEN** a resolution fails
- **THEN** the last membership stays in use

#### Scenario: Nodes disagree for a moment
- **WHEN** two nodes hold different memberships during a change
- **THEN** every read is still answered correctly under its prefix's mode, at worst fetched twice

### Requirement: Never in the way of the origin
The system SHALL answer 503 with a retry hint, at once, a request it cannot serve because the owner cannot be reached, a bound is met or it is shutting down, and SHALL keep serving what it holds when the origin cannot be reached, for prefixes whose mode allows a hit without asking.

#### Scenario: The owner is down
- **WHEN** a shard cannot connect to the owner of a key
- **THEN** it answers 503 within its connect bound and does not wait for the owner

#### Scenario: The origin is down
- **WHEN** the origin does not answer
- **THEN** hits under `immutable`, `through`, and `ttl` within its period are still served, and misses fail with the origin's error

#### Scenario: Shutting down
- **WHEN** a shard is told to stop
- **THEN** it finishes the responses in flight within a bound, refuses new requests with 503, saves its memory tier if it is set to, and exits

#### Scenario: A rolling update
- **WHEN** the nodes of a cluster set to save their memory tiers are stopped and started again one at a time on the same files
- **THEN** each node serves from what it held as soon as it is back, reads of its keys meanwhile are answered by the origin or the keys' owners for the time being, and no read returns a version its prefix's mode excludes

#### Scenario: A node says it is leaving
- **WHEN** a shard has been told to stop
- **THEN** it answers the request for its shards as one that is leaving, so that the other nodes and routing clients stop sending to it before its connections close

