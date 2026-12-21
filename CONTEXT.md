# OpenEFB

The OpenEFB context: a desktop EFB that hosts efbX's web frontend and is replacing the remote services that frontend depends on.

## Language

**Connector**:
The local OpenEFB HTTP/SSE server embedded in the desktop shell, serving the frontend and the `/efbx/...` API on port 35810.
_Avoid_: backend, local server, agent

**Cloud service**:
A remote HTTP service that supplies the Connector with account, catalogue, and other data it does not own locally.
_Avoid_: backend, cloud backend, upstream

**efbX cloud**:
The original Cloud service operated by efbX on efbX.io domains.
_Avoid_: backend, efbX backend

**Instance**:
One deployment of an OpenEFB Cloud service.
_Avoid_: server, node, tenant

**Instance operator**:
The person or organisation that runs an Instance, including supplying the efbX account used to ingest assets.
_Avoid_: admin, owner, tenant

**Local account**:
An account owned by an Instance, authenticating with tokens issued by that Instance.
_Avoid_: efbX account, pilot account, user
