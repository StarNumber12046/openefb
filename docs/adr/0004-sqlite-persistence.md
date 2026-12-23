# SQLite persistence

The new Instance owns local accounts, the application catalogue, and an index of ingested assets. We will store them in a single SQLite file using the `rusqlite` dependency already in the workspace, rather than JSON files or PostgreSQL. SQLite keeps a self-hosted Instance to one deployable file and deliberately reverses the deleted spec's "no database" non-goal.
