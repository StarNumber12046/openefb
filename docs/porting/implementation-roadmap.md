# OpenEFB implementation roadmap

Ordered by risk and dependency, not by feature polish. The unchanged efbX
frontend remains the primary UI; feature work ports the connector behavior
behind it.

The target interfaces and the invariants of the connector are defined by the
reverse-engineering notes under `docs/reverse-engineering/` and by the crates
of the workspace.

## Phase 1 — shell and server foundation

- [x] Rust workspace with `core`, `server`, and `shell` crates.
- [x] GPUI shell starts and opens a window.
- [x] Local server starts on the connector port and listens on all interfaces.
- [x] Exact `Local\efbX_SingleInstance` mutex behavior.
- [x] Graceful server shutdown.
- [x] Structured logging.
- [x] Windows WebView2 child adapter with a persistent profile.
- [x] WebView resize, readiness, focus, user-agent, and disposal behavior.
- [x] Settings and persistence layout under `%APPDATA%\efbX` and
      `%LOCALAPPDATA%\efbX`.

## Phase 2 — web shell compatibility

- [x] Inventory and document all 251 registered HTTP routes.
- [x] Add a WebView2 adapter for the unchanged frontend.
- [x] Reproduce safe disk static-file delivery, cache headers, MIME types, and
      byte ranges.
- [x] Reproduce encrypted `app.bin` loading and per-app caching.
- [x] Reproduce HTML injection and frontend response headers.
- [x] Reproduce frontend origin, token authentication, and API access policy.
- [x] Add the authenticated installed-app catalogue boundary for disk HTML.
- [x] Reproduce the case-insensitive dispatch and the universal cross-origin
      headers.
- [x] Reproduce the shared frontend persistence API: settings, simulator data,
      and the per-application private store.
- [x] Reproduce the `Settings.json` lifecycle: startup repair, last-known-good
      backup, hourly history and atomic replacement.
- [x] Port the OAuth callback and account/session bootstrap.
- [x] Integrate the installed frontend with the Rust connector.
- [x] Port the remaining shared routes (`/efbx/simdata`, `/simdata/status`).
- [x] Serve the encrypted navigation pack from `/efbx/navdata`.
- [x] Port the boot-critical account routes (`/efbx/auth/session`,
      `/efbx/airports`, `/efbx/settings/apps`, `/efbx/settings/appids`,
      `/efbx/settings/user`).
- [x] Port the boot-adjacent route contracts (`/efbx/apps/catalogue`,
      `/efbx/billing/summary`, `/efbx/backgrounds/state`,
      `/efbx/settings/events`).

## Phase 3 — simulator connection

- [x] Model SimConnect as its own crate seam.
- [x] Preserve connection/recovery behavior from the original connector.
- [x] Expose simulator status through the server.
- [x] Discover the installed aircraft and scenery of the simulators.
- [x] Add aircraft-profile loading.

## Phase 4 — aircraft and GSX integration

- [x] Fuel and payload routes.
- [x] Door and ground-equipment routes.
- [x] GSX command orchestration.
- [x] Aircraft-specific adapters: PMDG, Fenix, FlyByWire, IniBuilds, iFly,
      TFDi, BlueBird, FS Labs.
  - [x] `POST /ini/setfuel` writes the total fuel of the BlueBird 757 and
        sends the event of the iniBuilds aircraft.
  - [x] `POST /efbx/fuel/set` writes the fuel of the BlueBird 757, the
        iniBuilds aircraft, the FlyByWire aircraft, the FS Labs aircraft,
        the Fenix aircraft, the PMDG 737, the PMDG 777 and the TFDi MD-11.
  - [x] `POST /efbx/setpayload` writes the load of the TFDi MD-11, the
        iniBuilds A350, the iniBuilds A380, the BlueBird 757, the iFly 737
        MAX, the Fenix aircraft and the PMDG 737, and hands the load to the
        aircraft itself.
    - [x] The iniBuilds A380 writes the load into its stations three to
          twelve, divides the passengers over its cabins and empties its
          stations for the reset of the aircraft.
    - [x] The iFly 737 MAX divides the load over its nine stations with
          eighty-eight kilograms for every passenger.
    - [x] The Fenix aircraft writes the seats of its cabin and the weight of
          its three holds through the GraphQL service of the simulator.
  - [x] `GET /efbx/fenix/fuel/capacity` reads the capacity of the fuel of
        the Fenix aircraft.
  - [x] `POST /efbx/fenix/fuel/planned` writes the planned fuel of the
        electronic flight bag of the Fenix aircraft.
  - [x] `POST /tfdi/md11/setfuel` validates the order and writes the fuel of
        the electronic flight bag of the MD-11.
  - [x] The iFly 737 MAX rides the tanks of the simulator with the density
        of its electronic flight bag.
  - [x] The fuel of the PMDG 737 and the PMDG 777 drives the CDU of the
        aircraft itself. The port reads the screen of the CDU through the
        client data of the simulator and presses the keys of the CDU with the
        events of the aircraft.
  - [x] The state of the broadcast of the SDK of PMDG is kept by the
        connector and published in the answer of the order of the fuel and in
        the answer of the state of the fuel, with the warning of the aircraft
        whose broadcast is missing.
  - [x] The fuel of the TFDi MD-11 writes the register of the fuel of the
        electronic flight bag of the aircraft, reads it back and writes the
        direct tanks of the aircraft.
  - [x] The fuel of the iniBuilds A380 and the iniBuilds A220 writes a
        message into the CommBus of the simulator.
  - [x] `POST /efbx/simbrief/refresh` downloads the plan of the pilot from
        SimBrief and keeps it in the cache of the connector, and
        `GET /efbx/simbrief`, `GET /efbx/simbrief/json`,
        `GET /efbx/simbrief/xml` and `GET /efbx/simbrief/request-id` publish
        it.
  - [x] `POST /efbx/fenix/simbrief/apply` and
        `POST /efbx/fenix/simbrief/import` open the hidden window that drives
        the electronic flight bag of the Fenix aircraft and wait for the
        booking of its cabin.

## Phase 5 — account and lifecycle

- [x] Login/session/token refresh.
- [x] Publish the version check of the account (`/efbx/version`).
- [x] The application store of the account.
  - [x] `POST /efbx/apps/reorder` and `POST /efbx/apps/draft-order` remember the
        order that the pilot chose, in the draft of the account and in the
        backend of efbX.
  - [x] `POST /efbx/apps/onboarding/install` installs an application of the
        onboarding and keeps it in the journal of the onboarding.
  - [x] `POST /efbx/apps/onboarding/commit` tells the backend of efbX about
        every application of the journal and removes the journal.
  - [x] `POST /efbx/apps/retire-routemanual-lite` removes the retired route
        manual of the installation and tells the backend of efbX about it.
  - [x] `GET /efbx/apps/stream` publishes the stream of the repository that the
        account may use.
- [x] Update check and installer coordination.
  - [x] `GET /efbx/apps/install/status` reports the state of the installation.
  - [x] `GET /efbx/apps/install/bin` serves the archive of an installed
        application.
  - [x] `POST /efbx/apps/install` validates the request and starts the
        installation in the background.
  - [x] `POST /efbx/apps/install` downloads the package of the repository,
        verifies it against the hash that the repository publishes and replaces
        the folder of the application.
  - [x] `POST /efbx/apps/uninstall` removes the folder of the application
        locally and drops its archive.
  - [x] `POST /efbx/apps/uninstall` writes the record of the removal to the
        backend of efbX.
  - [x] `GET /efbx/admin/installstream` and `POST /efbx/admin/installstream`
        validate the request.
  - [x] The stream of the installation is read from and written to the backend
        of efbX.
- [x] Launcher and update coordinator behavior.
  - [x] `POST /efbx/launcher` starts the simulator that the request names.
  - [x] `GET /efbx/admin/msfslauncher` reports the simulator of the settings
        or of the detection.
  - [x] The Launchpad scans, stores and starts the companion applications of
        the pilot.
  - [x] The coordinator checks the version of the connector and reports the
        update.
  - [x] The coordinator downloads the installer of the update and verifies it
        against the manifest of the release.
  - [x] The coordinator runs the installer of the update and starts efbX again.
- [x] vPilot bridge compatibility.

## Phase 6 — feature parity

- [x] The logbook document of the account (`/efbx/flights/logbook`,
      `/efbx/flights/logbook/revision`, `/efbx/flights/logbook/delete`,
      `/efbx/flights/updatelogbook`,
      `/efbx/flights/logbook/import/status`).
  - [x] The landing events carry the PascalCase names of the original.
- [x] The visited countries of the logbook.
  - [x] `GET /efbx/flights/logbook/countries` reports the countries of the
        flights of the logbook.
  - [x] `GET /efbx/flights/logbook/countries/map` reports the boundaries of the
        countries, the boundaries of the states of the United States and the
        airports of the flights.
- [x] The import of the logbook of another application.
  - [x] `POST /efbx/flights/logbook/import/volanta/analyze` analyses the
        archive of the export and suggests the fields of the flights.
  - [x] `POST /efbx/flights/logbook/import/volanta` imports the flights of the
        archive into the logbook of the account.
  - [x] `GET /efbx/flights/logbook/import/status` reports the progress of the
        import.
- [x] The repair of the logbook (`POST /efbx/flights/logbook/repair`).
- [x] The tracked flights of the logbook.
  - [x] `GET /efbx/flights/current` reports the flight that the connector
        follows.
  - [x] `GET /efbx/flights/current/track` reports the live track of the route
        of the flight and the difference of its points.
  - [x] The connector writes the flight of the pilot into the logbook of the
        account when the flight ends, and it writes it only once.
  - [x] The connector keeps the flight of the pilot in a recovery file, so that
        the flight survives a crash of the connector, and it writes a flight
        that had already ended into the logbook when it starts.
- [x] Charts.
  - [x] `POST /efbx/charts/pdf-geometry` reads the straight lines of a page of a
        chart for the viewer of PDF.
  - [x] `POST /efbx/charts/theme` returns a chart in the colours of the night.
  - [x] `GET /efbx/charts` answers the list of the charts of the origin. It
        keeps the files of the charts in a cache, the way the original does.
  - [x] `GET /efbx/tiles/*` and `GET /efbx/sigwx/*` proxy the tiles and the
        weather of the origin.
- [x] The manuals of the account (`/efbx/manuals/get`,
      `/efbx/manuals/render`, `/efbx/manuals/upload`,
      `/efbx/manuals/createfolder`, `/efbx/manuals/rename`,
      `/efbx/manuals/delete`, `/efbx/manuals/move`).
- [x] Weather.
  - [x] `GET /efbx/weather/vatsim-atis` relays the ATIS of every airport of
        VATSIM.
  - [x] `GET /efbx/weather/daylight` relays the sunrise and the sunset of a
        place.
  - [x] `GET /efbx/weather/faa-atis` relays the ATIS of an airport of the
        FAA.
  - [x] `POST /efbx/weather/metar` relays the weather of the airports to the
        origin.
  - [x] `GET /efbx/weather/precipitation/*` proxies the tiles of the rain of
        the origin.
- [x] Performance.
  - [x] `GET /efbx/runways` publishes the runways of the dataset of
        OurAirports.
  - [x] `GET /efbx/runways/intersections` names the taxiways that meet the
        runways of an airport with the tiles of OpenFreeMap.
  - [x] `GET /efbx/navigraph/session` publishes the state of the connection of
        Navigraph of the account.
  - [x] `POST /efbx/navigraph/disconnect` removes the connection of Navigraph
        of the account.
  - [x] `POST /efbx/navigraph/auth` and `POST /efbx/navigraph/refresh` ask the
        service for the connection and for the renewal of the token. The
        address of the service is configurable, so the routes wait for the
        replacement of the origin.

  The weather of the airports (`POST /efbx/weather/metar`) belongs to the
  weather milestone above.
- [x] Screenshots and electronic briefing.
  - [x] `GET /efbx/screenshots/get` publishes the catalogue of the screenshots
        of the account, with the compact form and its entity tag.
  - [x] `GET /efbx/screenshots/render` publishes the picture of a screenshot
        as a document, as a picture or as its thumbnail.
  - [x] `GET /efbx/screenshots/take` captures the window of the simulator and
        writes the picture in the folder of the account.
  - [x] `POST /efbx/screenshots/save` saves the picture that the pilot edited.
  - [x] `POST /efbx/screenshots/delete` removes the picture of a screenshot
        and its metadata.
  - [x] `POST /efbx/screenshots/share` shares a picture with the friends of
        the pilot. It sends the picture and its thumbnail to the storage that
        the backend names.
  - [x] `GET /efbx/turnaround/status` publishes the phase of the turnaround
        and the two buttons of the operator.
  - [x] `GET /efbx/disembarkation/status` publishes the offer of the
        disembarkation of the arrival.
  - [x] `POST /efbx/disembarkation/start` starts the disembarkation of the
        arrival, either with GSX or with the instant reset of MSFS.
  - [x] `POST /efbx/disembarkation/complete` ends the deboarding of GSX early
        and clears the payload of the aircraft.
  - [x] `POST /efbx/disembarkation/secure-aircraft` removes the equipment of
        the passengers and closes the doors of the aircraft.
  - [x] `POST /efbx/turnaround/action` accepts the order of the operator and
        the decision of the cleanup of the arrival.
  - [x] `GET /efbx/msfs/jetway` and `POST /efbx/msfs/jetway` read and move
        the jetway of the simulator. They read the jetway data and the
        facilities of the extension of SimConnect that the original uses.
- [x] The local data of the WF2024 application.
  - [x] `GET /efbx/wf2024/aircraft` looks the registration of an aircraft up in
        the register of the installation and asks the service of JetLog when
        the register does not know the aircraft.
  - [x] `GET /efbx/wf2024/data/*` publishes the documents of the application
        with their entity tag. The port decrypts the database that the
        installation of efbX ships and keeps it in the memory of the process.
  - [x] `GET /efbx/wf2024/vatsim-history/manifest.json` and
        `GET /efbx/wf2024/vatsim-history/chunks/*` publish the history of
        VATSIM. The origin of the history is a setting of the server, because
        the service of efbX is to be replaced.
- [x] The local preferences of the connector.
  - [x] `GET` and `POST /efbx/settings/windows-startup` read and change the
        preference of the start of Windows and the registration of the
        current user.
  - [x] `GET` and `POST /efbx/settings/backups` publish the folders of the
        backups and remember the folder that the pilot chose.
  - [x] `GET` and `POST /efbx/scratchpad` serve the drawing board of the
        frontend and keep its state on the disk.
  - [x] `GET` and `POST /efbx/privacy` serve and change the consent of the
        privacy, which only the connector itself may read and change.
  - [x] `POST /efbx/admin/path/exists` and `POST /efbx/admin/folderpicker`
        check a path of the machine of the pilot and ask the dialog of the
        file system for a folder.
- [x] The legacy fuel routes of the simulator.
  - [x] `GET /efbx/simdata/getfuel` publishes the capacity and the level of
        the eleven tanks of the aircraft in kilograms.
  - [x] `POST /efbx/simdata/setfuel` fills the tanks of the aircraft with
        the amount of the body and reuses the adapters of the fuel.
  - [x] `GET /efbx/simdata/fuelingstatus` publishes the meter of the order
        of the fuel, the plan of SimBrief and the progress of the payload.
  - [x] `POST /efbx/simdata/fuelingplan` associates the order of the fuel
        with the plan of SimBrief or forgets it when the plan changed.
  - [x] `GET /efbx/simdata/cancelfueling` stops the order of the fuel and
        the loading of the payload.
  - [x] `GET /efbx/simdata/resetuplift` forgets the uplift of the last
        order of the fuel.
  - [x] `GET /efbx/simdata/finalloadsheet` publishes the state of the final
        loadsheet of the flight.
- [x] The local routes of the connector.
  - [x] `POST /efbx/analytics/app-active` counts the usage of the applications
        of the pilot, and only when the consent of the privacy allows it.
  - [x] `GET /efbx/airlines/logo` publishes the logo of an airline and the
        picture of that logo in silver. The address of the service is
        configurable, so the route waits for the replacement of the origin.
  - [x] `GET /efbx/audio/vpilot-capture/status` publishes the state of the
        capture of the transmissions of vPilot.
  - [x] `GET /efbx/audio/vpilot-capture/restart` starts the helper of the
        capture again for the process of vPilot.
  - [x] `GET /efbx/audio/last-transmission` publishes the audio of the last
        transmission of vPilot.
  - [x] `GET /efbx/fir/lookup` names the flight information region that covers
        a position, out of the boundaries and the names that the installation
        of efbX ships.
  - [x] `POST /efbx/mobile-app/qr` asks the portal of the account for the code
        of the application of the mobile phone. The address of the portal is
        configurable, so the route waits for the replacement of the origin.
  - [x] `POST /efbx/flights/current/restart-from-simbrief` ends the flight that
        the connector follows and starts a new one that carries the plan of
        SimBrief that the connector holds.
- [x] The presence of the pilot in the social network of efbX.
  - [x] The connector keeps the flight that ended in
        `Flights/last_presence_flight_state.json`, so that the presence still
        names the flight while the pilot does not fly. It forgets the flight
        when a new flight starts and when the pilot restarts the flight from a
        plan of SimBrief.
  - [x] The connector refreshes the flight that the presence keeps when the
        pilot corrects the entry of the flight in the logbook.
  - [x] The connector publishes the state of the pilot in a WebSocket, every
        minute, and it asks for an immediate update when the flight starts,
        when the plan changes and when the identity of the pilot changes. The
        address of the service is configurable, so the client waits for the
        replacement of the origin.
  - [x] `GET /efbx/social/presence` and `GET /efbx/social/presence-track`
        relay the presence of the social network of efbX. The address of the
        service is configurable, so the routes wait for the replacement of the
        origin.
- [x] The social network of efbX.
  - [x] `GET /efbx/social/friends`, `GET /efbx/social/requests`,
        `GET /efbx/social/blocked`, `GET /efbx/social/privacy`,
        `GET /efbx/social/summary` and `GET /efbx/social/realtime-token` relay
        the state of the social network of the account.
  - [x] `GET /efbx/social/shared-screenshots`,
        `GET /efbx/social/own-screenshot-shares` and
        `GET /efbx/social/shared-screenshot-url` relay the shares of the
        screenshots of the pilot.
  - [x] `GET /efbx/social/presence-track` relays the route of a pilot, and
        `GET /efbx/social/search` relays the search of a pilot, which accepts
        a text of two to sixty-four characters.
  - [x] `POST /efbx/social/request`, `POST /efbx/social/respond`,
        `POST /efbx/social/remove`, `POST /efbx/social/block`,
        `POST /efbx/social/unblock`, `POST /efbx/social/privacy` and
        `POST /efbx/social/revoke-screenshot` change the social network of the
        account, and the connector removes the fields that name the pilot that
        acts from the body of the request.
- [x] The billing of the account.
  - [x] `GET /efbx/billing/revision` relays the revision of the billing of the
        account, without a cache.
  - [x] `POST /efbx/billing/payment-method-portal` asks for the portal of
        Paddle, with the flow `manage`, `cancel` or `resume`.
  - [x] `POST /efbx/billing/checkout` asks for the transaction of the payment
        of the plan that the body names.
  - [x] `POST /efbx/billing/upgrade-preview` asks for the preview of the
        upgrade of the account to `premium_monthly` or `premium_annual`.
  - [x] `POST /efbx/billing/refresh-apps` refreshes the catalogue of the
        applications of the account, so that the applications that the pilot
        bought appear at once.
- [x] The link of Discord.
  - [x] `GET /efbx/discord/status` and
        `GET /efbx/discord/screenshot-destinations` read the state of the link
        of Discord, and the route of the destinations accepts the number of a
        server of Discord.
  - [x] `POST /efbx/discord/connect`, `POST /efbx/discord/disconnect` and
        `POST /efbx/discord/open` change the link of Discord. The frontend of
        Discord marks these requests with the header `X-EFBX-Discord-UI`.
  - [x] `POST /efbx/discord/post-screenshot`,
        `POST /efbx/discord/post-to-server` and
        `POST /efbx/discord/post-to-destinations` share a screenshot of the
        pilot in Discord, with a ticket of the backend and with the service
        that holds the screenshots.
- [x] The link of Raven.
  - [x] `POST /efbx/raven/settings` reads the state of the link of Raven and
        changes it, and it accepts only the requests of the account that is
        signed in, from the network of the machine of the pilot and from the
        frontend of the connector itself.
  - [x] `POST /efbx/raven/embed` gives the frontend of Raven the address, the
        credential and the state of the link, and it reads the challenge of
        forty-three characters of the pairing.
- [x] The tools of the developers of efbX.
  - [x] `GET`, `POST` and `DELETE /efbx/developer/key` relay the key of the
        developer of the account. The route accepts only the requests of the
        frontend of efbX, and a change of the key needs the header
        `X-EFBX-Developer-Key: 1`.
  - [x] `GET /efbx/admin/data` serves the page of the streams and the page of
        the users of the service of the data. The route serves them only to the
        application of the data of the developers on the machine of the pilot.
  - [x] `POST /efbx/admin/billing-action` and
        `POST /efbx/admin/developer-action` relay the actions of the
        application of the data of the developers.
  - [x] `GET /efbx/admin/shutdown` answers the frontend and then shuts the
        whole application of efbX down, the connector and the window together.
  - [x] The addresses of the service of the developers and of the service of
        the data are configurable, so the routes wait for the replacement of
        the origin.
- [x] The airspaces of the map of efbX.
  - [x] `GET /efbx/airspaces`, `GET /efbx/airspaces/list` and
        `GET /efbx/airspaces/status` publish the list of the five packs of the
        airspaces with their state, their cycle of the AIRAC and the reason of
        their last failure.
  - [x] The port downloads the packs of the airspaces from the service of the
        tiles in the background, removes the flight information regions, the
        flight information sectors and the airspaces of the class E of the
        United States, and keeps every pack encrypted in the cache of the
        account, with the key that the validation of the session returns.
  - [x] `GET /efbx/airspaces/{the pack}` serves the pack as a document of
        GeoJSON, and it serves only the features of the box of the query when
        the request names one.
  - [x] `POST /efbx/airspaces/query` reads the airspaces of a point, of a
        route, of the way ahead and of the flight of the pilot out of the cache
        of the packs.
- [x] The sign-in of the account and the connection of VATSIM.
  - [x] `POST /auth` keeps the access code of the account and the token of the
        renewal in the settings of the application, and it starts the
        application again.
  - [x] `POST /oauth/vatsim/validate` checks the access token of VATSIM and
        keeps the profile of the pilot.
  - [x] `POST /oauth/vatsim/refresh` renews the access token of VATSIM and
        forgets the connection when the service refuses the renewal.
  - [x] `POST /efbx/vatsim/disconnect` forgets the connection of VATSIM. The
        credentials live in the file `Vatsim.json` of the folder of the account,
        with the names of the fields of the original.
  - [x] The addresses of the service of VATSIM are configurable, so the routes
        wait for the replacement of the origin.
- [x] The name and the picture of the account.
  - [x] `POST /efbx/settings/profileimage` cuts the picture of the account to a
        square of a hundred pixels and asks the backend of efbX to keep it.
  - [x] `POST /efbx/settings/username` asks the backend of efbX to keep the new
        name of the account, and it accepts only the names that the original
        accepts.
  - [x] The address of the backend is configurable, so the routes wait for the
        replacement of the origin.
- [x] The pictures of the pilot and of the aircraft.
  - [x] `POST /efbx/image/upload` keeps the picture of the background of the
        application in the file `img/bg.json` of the data of the application.
  - [x] `GET /efbx/aircraft/image` publishes the picture of the aircraft of the
        flight of the pilot, with the cache of twenty-four hours and the cache
        of the refusals of fifteen minutes of the original.
  - [x] The address of the service of the pictures is configurable, so the route
        waits for the replacement of the origin.
- [x] The game of the bird that flies.
  - [x] `GET /efbx/flappybird/leaderboard` publishes the table of the scores of
        the game.
  - [x] `POST /efbx/flappybird/storescore` stores the score of the pilot in the
        backend of efbX.
  - [x] The addresses of the services of the game are configurable, so the
        routes wait for the replacement of the origin.
- [x] The trial navigation data of Lido.
  - [x] `GET /efbx/lido/waypoints`, `GET /efbx/lido/waypoints/status`,
        `GET /efbx/lido/navaids` and `GET /efbx/lido/navaids/status` answer
        with the status `410`, because the original removed the trial data of
        Lido.
- [x] The scenery that is installed.
  - [x] `GET /scenery/installed` publishes the snapshot of the packages of the
        scenery of every simulator that the installation holds.
  - [x] `GET /scenery/installed/rescan` scans the packages again before it
        answers.
  - [x] The scan reads the same files as the original, and it skips the same
        folders and the same codes of the airports.
- [x] The map of the wind of efbX.
  - [x] `GET /efbx/windy/embed` lends the ticket of the map of the wind to a
        frame of the frontend of efbX, and it answers a redirection to the map
        of the wind.
  - [x] The addresses of the service of the ticket and of the map of the wind
        are configurable, so the route waits for the replacement of the origin.
- [x] The connections of the flights of efbX.
  - [x] `GET /efbx/flight/connections` relays the answer of the backend of
        efbX, with the status and the kind of the document of the backend.
  - [x] The address of the backend is configurable, so the route waits for the
        replacement of the origin.
- [x] The navigation of the flight.
  - [x] `POST /efbx/navigation/magnetictrack` answers the magnetic track of
        every leg of the flight with the model of the magnetic field of the
        world of 2025.
  - [x] The port follows the assembly of the original, `efbX.dll`, where the
        decompiler misrenders the recurrence of the derivative of the
        associated Legendre polynomials.
  - [x] `POST /efbx/navigation/winds` asks the service of Open-Meteo for the
        wind of every leg of the flight and interpolates the wind between the
        two levels of pressure that surround the altitude of the leg.
  - [x] The address of the service of the forecast is configurable, so the
        route waits for the replacement of the origin.
  - [x] `GET /efbx/routemanual/grid-mora` publishes the grid of the minimum
        usable altitudes, as polygons and as labels, for the view of the map.
- [x] The picker of the files of the computer of the pilot.
  - [x] `POST /efbx/desktop/upload-picker` opens the window of the selection of
        a file and answers the file that the pilot chose, with its name and its
        kind.
  - [x] The route only answers the requests of the window of efbX, which carry
        the key of the picker and the address of the connector.
  - [x] The window of the selection lives in the shell of the port, which opens
        the dialogue of Win32 on a thread of its own.
- [x] The live activity of the flight.
  - [x] `POST /efbx/liveactivity/register` keeps the registration of the live
        activity of the flight that the phone of the pilot shows, and it accepts
        only the registration of the flight that the connector follows.
- [x] The development taxi-in of the flight.
  - [x] `POST /efbx/dev/flights/taxi-in` exercises the arrival and the
        disembarkation of the flight without flying it, and it accepts only the
        requests of the computer of the pilot.
- [x] The diagnostics of the memory of the connector.
  - [x] `GET /efbx/diagnostics/memory` publishes the memory of the process, the
        memory of the garbage collector and the memory that the connector tracks
        by itself.
- [x] The page of the subscription of the premium apps.
  - [x] A device that is not the computer of the pilot reads the page of the
        subscription while the account has no premium subscription, and the
        page is served before the access of the API is checked.
  - [x] The routes that stay readable without a subscription keep their
        answer: the state of the simulator, the public flight plans and the
        identity of the device.
  - [x] The native application of a phone reads the normal answer of the
        connector.

## Phase 7 — local efbx.io backend

- [x] The crate `openefb-efbx-backend` serves every service of efbX on one
      address, and every route keeps the path, the method, the status codes
      and the shape of the answer of the service that it replaces.
  - [x] The session of the account (`/auth/validate.php`,
        `/auth/refreshTokens.php`), with the binding of the account to the
        identity of the installation.
  - [x] The catalogue and the store of the applications (`/php/*`, `/apps/*`,
        `/stream/*`, `/version/*`).
  - [x] The billing of the account (`/billing/*`).
  - [x] The tools of the developers (`/developer/*`, `/data/*`).
  - [x] The link of Discord and the service of the screenshots
        (`/discord/*`, `/reserve`, `/upload`).
  - [x] The link of Raven (`/raven/*`).
  - [x] The social network (`/social/*`).
  - [x] The name and the picture of the account (`/user/*`).
  - [x] The pictures of the pilot and of the aircraft (`/get/*`).
  - [x] The game of the bird that flies (`/php/flappybirdStoreScore.php`,
        `/get/flappybirdLeaderboard.php`).
  - [x] The connections of the flights (`/flight/connections.php`).
  - [x] The map of the wind (`/windy/embed-ticket.php`).
  - [x] The tiles and the airspaces (`/pmtiles3/*`, `/airspaces/*`).
  - [x] The weather of the airports (`/v1/aviation`).
  - [x] The repository of the packages (`/download.php`).
  - [x] The history of VATSIM (`/history/v1/*`).
  - [x] The portal of the account (`/`, `/account/*`).
  - [ ] The charts. The service exists and reports that the charts are not
        available yet, because the charts are the last family of work.
- [x] One address switches the client app to the backend.
  - [x] The variable `OPENEFB_ORIGIN_EFBX` replaces the address of every
        service of efbX and keeps the path of every service.
  - [x] `ServerHandle::set_efbx_origin` replaces the backend while the
        connector runs, and it restores the addresses of efbX when the address
        is removed.
  - [x] Every variable `OPENEFB_ORIGIN_*` of a single service keeps working
        and wins over the address of the backend.
- [x] The program `openefb-efbx-backend` runs the backend on its own.
- [x] The key of the encrypted archives of the installed efbX.
  - [x] The backend hands the key to the accounts (`OPENEFB_EFBX_AES_CODE`),
        so the client app reads the archives that are already installed.
  - [x] The connector reads the key of the environment (`EFBX_AES_KEY`), so it
        reads the archives before the account is signed in.
- [x] The catalogue of the applications of the account is local and per-user.
  - [x] The backend serves the catalogue of every account from its own
        document `users/<user_id>/apps.json`, and the catalogue of the store
        from `appstore.json`, without a restart.
  - [x] The applications that the pilot adds or removes in the app layer on
        top of the placed catalogue.
  - [x] The program `openefb-efbx-sync` writes the catalogue of the account
        into its own per-user document, deriving the user id from its session,
        with the session that the installed efbX keeps.
  - [x] A legacy global `apps.json` is migrated into the per-user document of
        the account that synced it, so the pilot does not lose their home screen.
  - [x] The session of the tool lives in the document `auth.json` of the data
        root, so testing efbX renews the session of the installed efbX
        without taking the session of the tool away.
- [x] The assets of the frontend are kept in the cache of the client app.
  - [x] The scripts, the stylesheets and the pictures carry the headers of a
        cache and an etag, and a changed archive or file replaces the cache.
  - [x] The documents of HTML are never cached, because they carry the token
        of the shell of the request.
  - [x] The environment variable `OPENEFB_CACHE_ASSETS=0` answers with the
        headers of the original.
- [x] The session that the installation kept of the original backend.
  - [x] The backend adopts the session that it does not know and binds the
        identity of the installation to it, so the app stays signed in when it
        switches to the backend (`--no-adopt` refuses it).
- [x] The state of the backend lives in one data root of JSON documents and an
      `assets` folder, and every document is written atomically.
- [x] The connector reads the session, the catalogue and the relays of efbX
      from the local backend, and the tests of the connector drive it against
      the backend.
