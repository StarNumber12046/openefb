# The scenery that is installed

The connector of efbX scans the package folders of every simulator that it finds
and reports the scenery that the pilot may use. The scan reads the
`manifest.json` of every package, the `layout.json` of the package and the
`ContentHistory.json` of the package, so that the airports of the scenery are
known.

The scan is cached, and `/scenery/installed/rescan` refreshes the cache.

The sources are the decompiled `Program.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`: the snapshot at the line
14086, the scan at the line 13771 and the routes of the connector at the lines
27564 and 27589 of `WebServer.cs`.

## `GET /scenery/installed` and `GET /scenery/installed/rescan`

Both routes publish the same snapshot of the scenery that is installed. The
route `rescan` scans the packages again before it answers, while the route
`installed` answers the snapshot of the last scan.

The answer holds the shape that the original uses, whose names begin with a
capital letter:

```json
{
  "Success": true,
  "ScanSkipped": false,
  "Reason": "scanned",
  "UserCfgPath": "C:\\Users\\Pilot\\AppData\\Local\\Packages\\…",
  "InstalledPackagesPath": "…\\SimObjects\\Packages",
  "CommunityPath": "…\\Community",
  "ScannedAtUtc": "2026-12-17T10:11:12.1234567Z",
  "Count": 1,
  "CommunityPaths": ["…\\Community"],
  "SimDirectories": {
    "2020": {
      "UserCfgPaths": [],
      "InstalledPackagesPaths": ["…\\SimObjects\\Packages"],
      "CommunityPaths": ["…\\Community"],
      "OfficialPaths": [],
      "Launch": {
        "Detected": true,
        "Sim": "2020",
        "ExeName": "FlightSimulator.exe",
        "ExePath": "…\\FlightSimulator.exe",
        "WorkingDirectory": "…"
      }
    }
  },
  "Items": [
    {
      "FolderName": "fsx-airport",
      "PackageName": "fsx-airport",
      "Title": "An airport",
      "Creator": "A creator",
      "Version": "1.0.0",
      "ContentType": "Airport",
      "PackagePath": "…\\fsx-airport",
      "HasManifestJson": true,
      "HasLayoutJson": true,
      "SourceFolderName": "fsx-airport",
      "SourceCommunityPath": "…\\Community\\fsx-airport",
      "SourceType": "Community",
      "SourceSim": ["2020"],
      "FoundInMsfs2020": true,
      "FoundInMsfs2024": false,
      "DetectedAirports": {
        "EGLL": {
          "Icao": "EGLL",
          "ConfirmedIata": "LHR",
          "Name": "London Heathrow",
          "Latitude": 51.4706,
          "Longitude": -0.4619,
          "CoordinatesConfirmed": true,
          "CoordinateSource": "layout"
        }
      }
    }
  ]
}
```

The port keeps the same names of the fields, so that the frontend of efbX reads
the snapshot of the port as it reads the snapshot of the original.

## The scan

The scan walks the folders of the packages of every simulator that the port
finds. The port reads the folders of the simulators from the settings of the
connector, exactly like the original, so that both read the same installation.

The scan skips the folders that the original skips:

- every folder whose name holds `gsx-world-of-jetways`,
- the folder `bars-removals`,
- every folder whose name begins with `navigraph-nav`.

The scan never reports the airports whose codes the original never accepts:

```text
ORBX, TEST, MISC, VDGS, BASE, FVFR, NODE, NULL, DOOR, PMDG, OPEN, PAPA,
FSDT, PARO, BLUE, DATA
```

The scan never reads the airports whose codes the original never reads from a
layout:

```text
BGLX, TEXT, HTML, JSON, APTX
```

### The seams of the port

- The port keeps the snapshot of the scenery in `scenery::InstalledSceneryStore`,
  which holds the file of the settings of the connector, so that the port and
  the original read the same folders of the simulators.
- `ServerHandle::set_installed_scenery_settings_path` selects the file of the
  settings, and `ServerHandle::rescan_installed_scenery` scans the packages
  again, so that the tests may point the scan at a folder of their own.
