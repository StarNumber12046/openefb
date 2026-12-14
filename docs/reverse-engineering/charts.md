# The chart routes

The chart routes of the connector turn a chart of PDF into something the
frontend can draw. Two of them work entirely on the local machine: the route
that reads the geometry of a page and the route that returns the chart in the
colours of the night. The third one, `GET /efbx/charts`, is a proxy of the
efbX origin and is not part of the port yet.

The sources are the decompiled `ChartPdfGeometry.cs`, `ChartPdfTheme.cs` and
`WebServer.cs` of `efbPro_Connector` under
`tools/work/decompiled/efbX/efbPro_Connector/`.

## Access

The two local routes belong to the caller `pdfviewer` and to the route manual:

- `POST /efbx/charts/pdf-geometry`
- `POST /efbx/charts/theme`

The shell and the connector may call every registered route.

## `POST /efbx/charts/pdf-geometry`

The route reads the straight lines that the frontend draws over a chart. The
body of the request is the chart of PDF and the query holds the page to read.

The connector reads the chart with PdfPig. It reports every stroked path of
the page as a list of segments, in the coordinates of the user space of the
page, with the origin in the lower left corner.

### Failures

1. A request with a method other than `POST` answers `404` with the JSON of
   an unknown endpoint.
2. A query without a positive page number answers `400` with
   `{"ok":false,"error":"A positive PDF page number is required."}`.
3. A body that the connector cannot read within 30 seconds answers `408` with
   `{"ok":false,"error":"PDF upload timed out."}`.
4. A body that is larger than 26,214,400 bytes answers `413` with
   `{"ok":false,"error":"PDF exceeds the 25 MB limit."}`.
5. A body without `%PDF-` in its first 1024 bytes answers `400` with
   `{"ok":false,"error":"A PDF request body is required."}`.
6. A chart that the parser cannot read, or a page that the chart does not
   hold, answers `422` with
   `{"ok":false,"error":"The connector could not extract this PDF page."}`.
7. A parser that is busy answers `503` with
   `{"ok":false,"error":"Chart parser is busy; reopen the chart to retry."}`.

Every answer of the route carries `Cache-Control: no-store`. The answer of a
success carries `Content-Type: application/json; charset=utf-8`.

### The answer of a success

```json
{
  "ok": true,
  "source": "connector-pdfpig-v1",
  "fingerprint": "<64 upper case hexadecimal digits>:<the page>",
  "page": 1,
  "width": 612.0,
  "height": 792.0,
  "segments": [[10.0, 20.0, 110.0, 20.0]]
}
```

The `fingerprint` is the SHA-256 of the chart in upper case hexadecimal
digits, a colon and the page. It identifies the answer of the connector and
lets the frontend keep the geometry of a chart while it browses it.

The `width` and the `height` are the size of the transformed media box of the
page, cut by the crop box of the page. They are not changed by the rotation
of the page.

The `segments` are the lines of the stroked paths of the page. Every segment
holds the two ends of a line, `[x1, y1, x2, y2]`.

## The geometry of the original

The original reads the page with PdfPig. The port follows the same rules.

### The paths

The port keeps the path of the page as a list of subpaths. A subpath starts
with `m` (move) and holds `l` (line), `c` (curve) and the closing command.

- `m` moves the current point and starts a new subpath.
- `l` draws a line to the given point.
- `c` draws a curve to the given point. The curve does not add a segment to
  the answer, but it moves the current point.
- `v` and `y` are the shorthands of `c`.
- `h` draws a line to the point of the current x and the given y.
- `re` draws a rectangle. It starts a new subpath with its lower left corner
  and draws the four sides of the rectangle.
- `h` of the close command closes the subpath with a line to its first point.

The transformation matrix of the page applies to every point of the path.
The `cm` operator changes the matrix of the current state and `q` and `Q`
save and restore it.

### The paint operators

The answer holds only the stroked paths. The paint operator of the path sets
the flag of the stroke:

| Operator | Stroked | Filled |
| --- | --- | --- |
| `S` | yes | no |
| `s` | yes | no |
| `f`, `F`, `f*` | no | yes |
| `B`, `B*` | yes | yes |
| `b`, `b*` | yes | yes |
| `n` | no | no |

The clipping operators `W` and `W*` do not change the flag of the stroke.
They only set the path of the clip.

### The forms

A form (`Do`) adds the paths of the form to the paths of the page. The matrix
of the form and the matrix of the page apply to its points. The resources of
the form are the resources of the page when the form does not carry its own.

### The filter of the segments

A segment with a point that is not a number is left alone. A segment whose
length, measured as the sum of the two differences of the points, is shorter
than 0.01 is left alone. The answer holds at most 200,000 segments.

## `POST /efbx/charts/theme`

The route returns the chart in the colours of the night. The body of the
request is the chart of PDF and the query may hold `ground=1` for the chart
of the ground.

### Failures

1. A request with a method other than `POST` answers `404` with the JSON of
   an unknown endpoint.
2. A request without a signed-in account answers `401` with
   `{"error":"Signed-in user unavailable"}`.
3. A body whose type is not `application/pdf` answers `415` with
   `{"error":"Expected application/pdf"}`.
4. A body that is larger than 16,777,216 bytes answers `413` with
   `{"error":"Chart exceeds conversion size limit"}`.
5. A converter that is busy answers `503` with
   `{"error":"Chart converter busy; use original viewer"}`.
6. A body that the connector cannot read within 30 seconds answers `504` with
   `{"error":"Chart conversion timed out; use original viewer"}`.
7. A chart that the converter cannot read answers `422` with the JSON of the
   failure.

Every answer of the route carries `Cache-Control: no-store`.

The JSON of a failure holds the fields `error`, `exceptionType`, `detail` and
`innerException`:

```json
{
  "error": "Chart vector conversion failed",
  "exceptionType": "NotSupportedException",
  "detail": "PDF annotations require the original viewer.",
  "innerException": null
}
```

### The answer of a success

The answer is the chart of PDF with the colours of the night. It carries:

- `Content-Type: application/pdf`,
- `X-efbX-Chart-Theme: night-vector-v1`,
- `X-efbX-Chart-Cache: Hit` or `Miss`.

The connector keeps the answer of a chart for half an hour. The key of the
cache is `night-vector-v25-nice-light-colours:<ground>:<the SHA-256 of the
chart in upper case hexadecimal digits>`. The cache holds 32 charts and at
most 67,108,864 bytes; the chart that was used the longest ago is left out
first.

### The chart that the connector cannot convert

The connector gives up and asks the frontend to use the original viewer when
the chart holds a feature that the night theme does not support:

- shadings,
- a pattern that is not a tiling pattern of type 1,
- a colour space of `DefaultRGB`, `DefaultGray` or `DefaultCMYK`,
- a font of type 3,
- a blend mode or a soft mask in the state of the graphics,
- a transfer function,
- a raster image,
- an annotation,
- a missing resource,
- more than 16 pages, or no page at all.

## The colours of the night

The port maps the colours of the chart one by one, in the order of the
original.

1. The colour `[141, 100, 111]` keeps its colour, unless the chart is the
   chart of the ground.
2. The colour `[201, 143, 193]` keeps its colour.
3. The colour `[179, 50, 50]` becomes `[215, 97, 103]`.
4. The colour `[25, 26, 104]` becomes `[179, 182, 215]`.
5. The colour `[254, 127, 29]` becomes `[229, 120, 19]`, unless the chart is
   the chart of the ground.
6. The colours `[248, 24, 13]` and `[248, 178, 12]` keep their colour, unless
   the chart is the chart of the ground.
7. The colour `[251, 15, 12]` keeps its colour, unless the chart is the chart
   of the ground.
8. The colour `[255, 26, 0]` becomes `[179, 51, 45]`.
9. The colour `[170, 194, 222]` becomes `[75, 99, 126]`.
10. The colour `[24, 96, 161]` becomes `[65, 155, 235]`.
11. The colour `[255, 153, 153]` becomes `[185, 100, 100]`.
12. The colour `[255, 0, 0]` becomes `[255, 127, 127]`.
13. The colour `[10, 80, 161]` becomes `[65, 155, 235]`.
14. The colour `[42, 0, 124]` becomes `[45, 0, 130]`.
15. The colour `[227, 123, 95]` becomes `[149, 80, 65]`.
16. The colour `[64, 64, 64]` becomes `[1, 5, 16]`.
17. The colour of the land of the chart becomes the colour of the land of the
    night, unless the chart is the chart of the ground.
18. The colour `[199, 222, 223]` becomes `[9, 35, 50]`.
19. A green colour keeps its colour.
20. The colour of a symbol of the ground keeps its colour, when the chart is
    the chart of the ground.
21. Every other colour becomes `1 - the colour + the smallest colour of the
    three multiplied by the background`.

The colours of the first sixteen rules are matched with a tolerance of 0.5
and the eighteenth rule with a tolerance of 12.

The background of the night is `[41/255, 47/255, 55/255]`.

### The colour of the land

The colour of the land is interpolated between the six colours of the table
of the day and the six colours of the table of the night:

| Day | Night |
| --- | --- |
| `[255, 255, 255]` | `[41, 47, 55]` |
| `[252, 244, 230]` | `[36, 41, 50]` |
| `[251, 234, 205]` | `[31, 35, 44]` |
| `[246, 220, 178]` | `[23, 27, 36]` |
| `[243, 198, 132]` | `[11, 18, 26]` |
| `[238, 177, 92]` | `[1, 2, 6]` |

A colour whose red is not larger than its blue by 1/255 is not the colour of
the land. A colour that lies on the line between two colours of the day, with
an error of at most 0.5, is the colour of the land.

### The colour of a symbol of the ground

A colour is the colour of a symbol of the ground when its hue is 65 degrees
or less, or 345 degrees or more, or between 185 and 260 degrees. A colour
without a colour of its own, that is a colour whose largest channel is zero
or whose spread of the channels is less than 1/255, is never the colour of a
symbol of the ground.

### The colour of the source

A colour whose three channels are at least 509/510 is the white of the source
and is written as white over the background of the night.

## The changes of the chart

The connector writes the chart again with PdfSharp and changes the colours of
the operators of the page, of the forms and of the patterns.

- The state of the graphics gains `/EfbxNightOpaqueColour`, which holds an
  alpha of 1 for the fill and for the stroke, so that the elements that draw
  over the background keep their opacity.
- The state of the graphics gains `/EfbxNightAlpha<the SHA-256 of the alpha
  values>`, which holds the alpha of the elements that draw over the
  background of the night. The key is the SHA-256, in upper case hexadecimal
  digits, of the text `<the alpha of the fill>,<the alpha of the stroke>`.
  The alpha of the elements that are red is 0.4.
- The page begins with the background of the night, drawn over the media box
  of the page:

  ```
  q 0.1607843137254902 0.1843137254901961 0.21568627450980393 rg x1 y1 w h re f Q
  1 g 1 G
  ```

- The colours of the ground and of the source are written around the operator
  that draws them, so that they do not change the colour of the elements that
  follow.

The operators that the connector writes into the stream are skipped by the
state machine that reads the stream, so that they do not change the colours
of the rest of the chart.

## The cache and the gates

The connector holds two gates and two caches.

| | Geometry | Theme |
| --- | --- | --- |
| The gate | 1 place, 30 seconds of waiting | 2 places, 5 seconds of waiting |
| The cache | 16 answers, 33,554,432 bytes | 32 charts, 67,108,864 bytes |
| The life of the cache | none | 30 minutes |

The theme holds a second gate of one place around the conversion itself. The
answers that the cache holds are left out first in the order of their use.

## The port

The Rust connector keeps the two local routes in
`crates/openefb-server/src/charts.rs`. The reading of the geometry is in
`chart_geometry.rs`, the conversion of the colours is in `chart_theme.rs` and
the matrix and the boxes of the pages are in `chart_pdf.rs`.

The port reads and writes the charts with `lopdf`, a pure Rust library. The
original uses PdfPig to read a chart and PdfSharp to write it. The port
follows the same rules, but it does not carry the features that the original
does not need.

The port keeps the gate of the theme of two places and the gate of the
conversion of one place. The gate of the geometry of one place answers `503`
when a request waits for it for more than 30 seconds, as the original does.
