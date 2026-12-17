# Reverse-engineering findings

These documents summarize durable behavior recovered from the installed efbX
assemblies and web payload. Generated decompilation remains under the ignored
`tools/work/` directory and is not committed.

- [Architecture](architecture.md)
- [Processes and startup](processes-and-startup.md)
- [Persistence and local data](persistence-and-data.md)
- [HTTP route inventory](route-inventory.md)
- [HTTP and frontend delivery](http-and-static-delivery.md)
- [The page of the subscription of the premium apps](premium-subscription.md)
- [The addresses of the services of efbX](origins.md)
- [Frontend HTTP contract](frontend-contract.md)
- [Phase 2 frontend integration](phase-2-frontend-integration.md)
- [The SimConnect architecture](simconnect.md)
- [The fuel and payload routes](fuel-and-payload-routes.md)
- [The door and ground-equipment routes](door-and-ground-equipment-routes.md)
- [The GSX Remote API v2](gsx-remote-api.md)
- [Account session and VATSIM OAuth](account-session-and-oauth.md)
- [The account bootstrap routes](account-bootstrap-routes.md)
- [The boot-adjacent route contracts](boot-adjacent-routes.md)
- [The vPilot bridge](vpilot-bridge.md)
- [The logbook routes](logbook-routes.md)
- [The repair of the logbook](logbook-repair.md)
- [The tracked flight of the pilot](tracked-flights.md)
- [The presence of the pilot in the social network of efbX](presence.md)
- [The social network of efbX](social-network.md)
- [The billing of the account](billing.md)
- [The link of Discord](discord.md)
- [The link of Raven](raven.md)
- [The visited countries of the logbook](visited-countries.md)
- [The import of the logbook of another application](volanta-import.md)
- [The manual routes](manuals.md)
- [The launcher, the Launchpad and the local installer routes](launcher-and-installer.md)
- [The update check and the installer coordination](updater.md)
- [The chart routes](charts.md)
- [The airspaces of the map of efbX](airspaces.md)
- [The weather routes](weather.md)
- [The performance routes](performance.md)
- [The screenshot routes](screenshots.md)
- [The electronic briefing routes](electronic-briefing.md)
- [The native jetway of the simulator](native-jetway.md)
- [The adapters of the aircraft](aircraft-adapters.md)
- [The fuel of the PMDG aircraft](pmdg-cdu-fuel.md)
- [The plan of SimBrief and its import into the Fenix aircraft](fenix-simbrief.md)
- [The local data of the WF2024 application](wf2024-data.md)
- [The local preferences of the connector](local-preferences.md)
- [The administrative routes of the connector](admin-routes.md)
- [The tools of the developers of efbX](developer.md)
- [The local routes of the connector](local-routes.md)
- [The sign-in of the account and the connection of VATSIM](vatsim.md)
- [The name and the picture of the account](identity.md)
- [The pictures of the pilot and of the aircraft](images.md)
- [The game of the bird that flies](flappybird.md)
- [The connections of the flights of efbX](flight-connections.md)
- [The map of the wind of efbX](windy.md)
- [The scenery that is installed](scenery.md)
- [The navigation of the flight](navigation.md)
- [The legacy fuel routes of the simulator](simdata-fuel.md)
- [The connection of Navigraph](navigraph-auth.md)
- [The downloads of the applications](app-downloads.md)
- [The flow of the updates](updates-flow.md)
- [Application package (`app.bin`) format](app-bin-format.md)
- [Installed frontend application payloads](frontend-app-payloads.md)

## Method and confidence

Findings are based on the installed managed assemblies, their portable PDBs,
and the files shipped under `C:\Program Files\efbX`. Statements about route
names and implementation details should be verified against the cited
decompiled source when behavior changes.

The proprietary frontend and data payloads are treated as implementation
inputs only. They are not copied into this repository.
