# The local data of the WF2024 application

The connector of efbX serves the local data of the WF2024 application to its
frontend. The data is an encrypted SQLite database that the installation of
efbX ships, and the two other routes of the application relay the history of
VATSIM that efbX itself serves.

The source is the decompiled `WebServer.cs` and `VatsimHistoryCache.cs` of the
connector under `tools/work/decompiled/efbX/efbPro_Connector/`. The database
was inspected with the tools of `tools/`.

## The database of the application

The installation of efbX ships the file `Data\wf.dat` next to the assembly of
the connector. The file is **not** a SQLCipher database. It is a plain SQLite
database that the original encrypts with AES in the mode of the blocks:

| Property | Value |
| --- | --- |
| Cipher | AES-256-CBC |
| Key | The base64 of `LsX/kKWO` + `h5ZZ+lQP` + `HIBeNYmZ` + `qFC8qtPE` + `mGj6oRik` + `aiQ=` (32 bytes) |
| Vector | The first sixteen bytes of the file |
| Padding | PKCS#7 |
| Plaintext | A SQLite database (`SQLite format 3\0`) |

The key lives in the assembly of the original. It is reproduced here because
the port has to read the data of an existing installation of efbX; the
encrypted file itself is never copied into this repository.

The decrypted database of the shipped file holds two tables, both of them
`WITHOUT ROWID`:

```sql
CREATE TABLE aircraft (
    registration_key TEXT PRIMARY KEY,
    reg_no TEXT,
    manufacturer_icao TEXT,
    model TEXT,
    registered_date TEXT,
    serial_no TEXT,
    aircraft_icao TEXT
) WITHOUT ROWID;

CREATE TABLE resources (
    resource_key TEXT PRIMARY KEY,
    json TEXT,
    etag TEXT
) WITHOUT ROWID;
```

The register of the aircraft holds 573 452 rows. The register is keyed by the
registration without its punctuation, so `G-ABCD` is stored below the key
`GABCD`. The table of the documents holds five documents: `boundaries`, `fir`,
`fir-callsign-suffix`, `schedule` and `uir`. The entity tag of a document is
the SHA-256 of its body.

The original keeps the decrypted database in a connection of its own and opens
it when the first reader asks for it. The port keeps the same connection and
loads the database into the memory of the process once
(`crates/openefb-server/src/wf2024.rs`).

## The route of the register

`GET /efbx/wf2024/aircraft` looks an aircraft up in the register.

The registration comes from the parameter `registration` or, when that one is
missing, from the parameter `reg`. The original removes every character that
is not a letter or a digit and writes the registration in upper case. The
parameter `aircraftIcao` is treated the same way and may not be longer than
four characters.

| Condition | Answer |
| --- | --- |
| The registration is empty, longer than 32 characters, or the type code is longer than 4 characters | `400` with `{"success":false,"error":"A valid aircraft registration is required."}` |
| The register knows the aircraft and the type code matches | `200` with the aircraft and `Cache-Control: public, max-age=86400` |
| The register does not know the aircraft, but JetLog does | `200` with the aircraft of JetLog and `Cache-Control: public, max-age=86400` |
| The register knows the aircraft, but the type code does not match and JetLog does not answer | `200` with the aircraft of the register and `Cache-Control: public, max-age=3600` |
| The register does not know the aircraft and JetLog does not answer | `404` with `{"success":false,"error":"not_found"}` and `Cache-Control: public, max-age=3600` |
| The database is not installed | `503` with `{"success":false,"error":"wf2024_data_not_installed","detail":"…"}` |
| The database cannot be read | `500` with `{"success":false,"error":"wf2024_aircraft_lookup_failed"}` |

The answer of a successful read holds these fields:

```json
{
  "regNo": "G-ABCD",
  "manufacturerIcao": "AIRBUS",
  "model": "A320",
  "registeredDate": null,
  "serialNo": "1234",
  "aircraftIcao": "A320",
  "source": "local"
}
```

The source is `local` when the register of the installation answered and
`jetlog` when the service of JetLog answered.

The order of the reads matters: the original asks the service of JetLog even
when the database of the installation is missing, and it only reports the
missing database when the service does not answer either.

## The service of JetLog

When the register does not know the aircraft, the original asks the service of
JetLog:

```text
https://jetlogapp.com/api.php?api_key=jetlog_live_5798d3da71428a6009a382ef&reg=<registration>
```

The registration is sent in lower case. The answer of the service looks like
this:

```json
{
  "status": "success",
  "data": {
    "REGISTRATION": "G-ABCD",
    "Aircraft ICAO": "A320",
    "AIRCRAFT": "A320",
    "MSN": "1234"
  }
}
```

The original accepts the answer only when the registration of the answer is
the registration that was asked for and when the type code of the answer
matches the type code that was asked for. The port keeps both rules.

The service of JetLog is a third party, so the port keeps its address in one
place and may point it at another service.

## The route of the documents

`GET /efbx/wf2024/data/*` publishes one of the documents of the application.
The key of the document is the part of the path that follows
`/efbx/wf2024/data/`, without the slashes at its ends and in lower case.

| Condition | Answer |
| --- | --- |
| The document exists | `200` with the body of the document, `Content-Type: application/json; charset=utf-8`, `Cache-Control: no-cache, must-revalidate` and the entity tag of the document |
| The request carries the entity tag of the document | `304` without a body |
| The document does not exist | `404` with `{"success":false,"error":"not_found"}` |
| The database is not installed | `503` with `{"success":false,"error":"wf2024_data_not_installed","detail":"…"}` |
| The database cannot be read | `500` with `{"success":false,"error":"wf2024_data_request_failed"}` |

The entity tag is the value of the column `etag` of the document, wrapped in
double quotes.

## The history of VATSIM

The two remaining routes of the application relay the history of VATSIM that
efbX itself serves. The original keeps that history in the cache of the
account, below `%APPDATA%\efbX\cache\vatsim-history\v1`, and reads it from
`https://vatsim-history.efbx.io/history/v1/`.

The service of efbX is to be replaced, so the port has no address of its own:
the origin of the history is a setting of the server and a missing value
disables the two routes.

### The manifest

`GET /efbx/wf2024/vatsim-history/manifest.json` publishes the manifest of the
history. The original asks the service for a new manifest once a minute,
keeps the manifest of the disk when the service cannot be reached and serves
the manifest of the disk while it is younger than two days.

The manifest is an object of the version `1` that names between one and a
hundred ninety two pieces:

```json
{
  "version": 1,
  "chunks": [
    { "path": "chunks/1-<digest>.json", "first": 1, "last": 2 }
  ]
}
```

Every piece must carry a path below `chunks/`, a name of the form
`<digits>-<digest>.json` and a range of frames. A manifest that breaks one of
these rules is refused, and so is a manifest that names a piece twice.

| Condition | Answer |
| --- | --- |
| The manifest is known | `200` with the body of the manifest and `Content-Type: application/json; charset=utf-8` |
| The manifest is older than a minute | The same answer with the header `X-efbX-History-Stale: 1` |
| The manifest is not known | `503` with `{"error":"vatsim_history_unavailable"}` |

Every answer of the history carries `Cache-Control: no-store` and
`X-Content-Type-Options: nosniff`.

### The pieces

`GET /efbx/wf2024/vatsim-history/chunks/*` publishes a piece of the history.
The original serves a piece that it has on the disk, downloads the pieces that
it does not have and refuses the pieces that neither the manifest nor the
cache knows.

The name of a piece must match the pattern `\A[0-9]{1,12}-[0-9a-f]{64}\.json\z`
and the digest of the name must be the SHA-256 of the body of the piece. The
original decompresses the piece, compares the digest and refuses a piece that
does not match.

| Condition | Answer |
| --- | --- |
| The piece is known | `200` with the piece, `Cache-Control: private, max-age=3600, immutable` and `Vary: Accept-Encoding` |
| The frontend accepts the compression | The piece is sent compressed with `Content-Encoding: gzip` |
| The frontend does not accept the compression | The piece is sent decompressed |
| The cache does not know the piece | `404` with `{"error":"vatsim_history_chunk_not_found"}` |
| The piece cannot be fetched | `503` with `{"error":"vatsim_history_chunk_unavailable"}` and `Retry-After: 30` |

The original keeps the pieces of the history compressed on the disk, removes
the pieces that are older than two days and the pieces that do not fit in the
256 MB that the cache may use, and waits thirty seconds before it asks for a
piece that failed again.

The port keeps the same rules
(`crates/openefb-server/src/vatsim_history.rs`).
