## ADDED Requirements
### Requirement: Reading through a cache
The system SHALL let a client be built with the shards of a cache and a deadline, and then send each fetch, ranged fetch, `stat`, `head` and `get` to the shard that owns its key, signed with the client's cache credentials, and send the same request to the origin with the origin's credentials when the shard does not answer within the deadline, cannot be connected to, or answers 503; SHALL send each write of a key under a prefix the cache serves (a store, an erase, a `put`, and a copy, which writes its destination key) through the owner shard of that key, and to the origin directly when the shard cannot take it, then telling the owner of each key it wrote directly or may have written there, a write whose answer was lost included; SHALL accept the shards as a list or as a DNS name it resolves on its own schedule; and a client built without shards SHALL behave as before.

#### Scenario: Straight to the owner
- **WHEN** a client built with a cache's shards fetches a key
- **THEN** the request goes to the shard that owns the key and is not relayed

#### Scenario: The cache is slow
- **WHEN** the shard has not answered when the deadline passes
- **THEN** the same fetch is sent to the origin and its result is what the caller receives, once

#### Scenario: The cache is gone
- **WHEN** no connection to the shard can be opened
- **THEN** the fetch goes to the origin without waiting for the deadline, and the shard is tried again on the client's own schedule

#### Scenario: No shards given
- **WHEN** a client is built without shards
- **THEN** every request goes to the origin as it does today

#### Scenario: Writes
- **WHEN** a client built with shards stores or erases a key under a prefix the cache serves
- **THEN** the write goes through the owner shard

#### Scenario: A write when the owner is down
- **WHEN** the owner shard cannot be connected to, answers 503, or the write was not sent when the deadline passes
- **THEN** the write is sent to the origin directly and its result is what the caller receives

#### Scenario: A copy goes to the owner of its destination
- **WHEN** a client with shards copies one key to another
- **THEN** the copy goes through the shard that owns the destination key, and a read of the destination afterwards is never the object the shard held before the copy

#### Scenario: A write of unknown outcome is not sent twice by itself
- **WHEN** a write was sent to the shard and no answer came
- **THEN** the caller receives the unknown outcome as it does today, and the client does not repeat the write at the origin on its own

#### Scenario: The owner is told afterwards
- **WHEN** a client wrote keys directly and the owner answers again
- **THEN** the client tells the owner those keys before it reads them through the cache again, reads them from the origin until then, and keeps a bounded number of such keys, reading from the origin for a prefix whose notices it could not keep

#### Scenario: Shards behind a name
- **WHEN** a client is built with a headless service's name and the cache is scaled
- **THEN** the client resolves the name on its own schedule, learns the shards from the nodes, and routes by the new membership
