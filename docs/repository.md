# Synchronize a CashCraft book

Each device keeps a private SQLite file. The desktop app and CLI can work offline between syncs.
Run sync from the CLI with the desktop window closed. There is no background upload.
Keep independent backups. Opening a file with this build upgrades it to format 15 after backup,
including local books. Earlier builds cannot open format 15.

## Connect

Use a [Craft Repository v1 server](https://github.com/mmazzieri/craft-repository/blob/main/docs/server.md)
and an account token from its operator. On each device supply these process environment variables
from a private shell or secret manager. Keep them out of scripts, command history and logs.

| Name | Value |
|---|---|
| `CASHCRAFT_REPOSITORY` | HTTPS origin such as `https://books.example.org`, with optional port. No path, credentials or redirects. Plain HTTP is accepted only at 127.0.0.1 or [::1] for testing. |
| `CASHCRAFT_TOKEN` | A bearer token for this device on the same account |
| `CASHCRAFT_PASSPHRASE` | The account passphrase, chosen when initializing the account |
| `CASHCRAFT_RECOVERY` | Optional recovery key, used instead of the passphrase to unlock an existing account |

Initialize the account's keys only once, skipping this step if another Craft client already did it.
Choose a new private recovery file outside the book folder. Keep it offline in a safe place.
A token alone cannot recover the book.

```sh
cashcraft-cli data repository init /private/recovery.txt
```

On the first device select an existing book outside any shared or synchronized folder.
The command creates a new space and prints its ID. If the first transfer is interrupted after
the file is connected, resume with `sync`. The offline `status` reports the connection,
initial upload and pending ledger entries. A zero count says nothing about other changes or devices.

The original book is the only replica that can assign quote numbers and issue invoices and
credit notes. Other devices can prepare drafts and sync them back for issuance. Always use
`clone` to add a device. Copying an active database duplicates its identity and issuing authority.
Keep backups and standalone exports out of service while the original is still issuing documents.

```sh
cashcraft-cli --db first.db data repository create
cashcraft-cli --db first.db data repository status
```

On a second device, select the same repository and account. Replace SPACE with the ID from the
first device. The destination must be new and on a filesystem that supports hard links.

```sh
cashcraft-cli data repository list
cashcraft-cli --db second.db data repository clone SPACE
```

## Exchange changes

After editing, run the first command on the first device and the second on the second device.
Repeat on the first device if the second also uploaded changes. The counts include internal
records and deletions. A second sync with no changes should send and receive zero records.

```sh
cashcraft-cli --db first.db data repository sync
cashcraft-cli --db second.db data repository sync
```

Concurrent edits to different records merge. An entry with all its postings is one record.
A draft and all of its lines are resolved together. Two invoices from the same quote and two
valuations for the same account and day also require a choice.
If both versions of a record changed differently, sync stops and lists the conflicting keys.
Clone the remote space into another new file to inspect it. Replace CODE below with the review
code from the conflict report. A change to either book invalidates the code. After review, choose the local
or remote version for **all conflicting records**. This includes conflicts with deletions.
The command saves verified standalone copies of both books beside the local file before
applying that choice. It reports both paths. Inconsistent combinations such as broken references,
unbalanced entries or changes to issued invoices are refused. Reconcile those edits in CashCraft
before retrying. An interrupted or racing sync may already have published a complete book.
Run sync again to reconcile the local cursor.

```sh
cashcraft-cli --db first.db data repository sync --resolve local --review CODE
```

To leave the service, export a new standalone database and open the reported path.
To move to another server, use that copy with `create` on the new server and clone it on
the other devices. The old space and original file remain intact.

```sh
cashcraft-cli --db first.db data repository export ./copies
```

## Storage and limits

CashCraft reads the local book and its queue in one transaction. It uses the client's space keys
to identify immutable records by content. Index pages list up to 512 records. A single head
record publishes the page list after all writes succeed. Only then can old records be removed.
A concurrent write stops publication or cleanup and requires a retry. The client downloads
changes since the last round, or the full space if the server has retired that history.

Every sync compares the full logical book in memory. Individual sealed records, including a complete
entry, an index page and the head, must fit the server's record limit. The client checks the merged
book in memory with the local schema before publishing. A restore imports whole rows with local
triggers suspended on a dedicated connection, recomputes turnover and validates references, balances
and the resulting records before commit. No schema or SQL comes from the repository.
The local SQLite database, cached previous records, conflict copies and exports are **not encrypted
by this feature**. The server sees the account, app, space, opaque IDs, padded sizes and write times.
The CLI never stores the token, passphrase or recovery key in the database.
