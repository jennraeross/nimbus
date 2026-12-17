# Performance notes

Nothing here is a benchmark result yet. These are the design choices that decide how the app
behaves on big folders, and the fixtures to test them with.

## Choices

- One column reads its folder once, on demand, on a two-worker listing queue. The newest request
  for a folder wins and stale reads stop between entry batches; a 32-folder raw listing cache
  serves repeats and new sort rules without a new disk read.
- A focused-folder watch refreshes the column after a 250 ms debounce. Navigation never re-reads a
  parent column.
- Rows are virtualised with `ScrollArea::show_rows`; only visible rows plus one screen are laid out.
- Sorting runs on the loaded vector, once, when the sort rule or folder changes.
- Filtering rebuilds an index list; it does not touch the disk.
- Thumbnails decode with EXIF orientation on a small priority worker pool (Quick Look and
  large previews before grid thumbnails; stale queued jobs are dropped), are capped at 192 px
  for the grid and 1024 px for Quick Look, the side pane and the Miller preview column, live in
  a 220-entry, 64 MiB byte-budget LRU texture cache, and are stored on disk under the user
  cache folder (256 MiB cap, trimmed oldest-first on start and during writes). Opaque
  thumbnails use JPEG q85 and transparent ones use lossless QOI; each file stores the full
  key and a hit renews its time. Embedded JPEG previews in JPEG (EXIF/MPF) and RAW files are
  read by byte range when they cover the requested size, and decoded images use a fast
  bilinear downscale. One preview decode serves every pane; the grid thumbnail shows while the
  sharp preview decodes, and a decoded preview serves the grid without another decode. Worker
  results are polled every 30 ms while pending.
- Preview text is capped at 1 MiB, lines at 16 KiB, refuses binary input early, is highlighted
  with syntect and two-face's bundled syntax set (about 220 languages) on worker threads,
  wrapped to the pane width (cached per width) and drawn a
  row at a time with `show_rows` in a vertical scroll.
- PDF pages (up to 100 pages, one helper process and one file read per document, one page
  per request and a 5 MiB raw pixel budget per page, through craft-pdf raster), SVG, extra image
  formats (through craft-image-codecs), RAW
  embedded previews (or rawler decode with a bilinear demosaic when there is none), video
  frames with ffprobe metadata, audio tags with cover art and ffprobe fallback, and
  Office/OpenDocument/RTF text extraction including legacy `.doc`/`.xls`/`.ppt` run in the
  separate `nimbus-preview` helper inside the OS sandbox: one request per process (one process per PDF document), 3 s hard timeout (8 s per PDF page),
  file reads capped at 32 MiB (RAW and Office 64 MiB, SVG 16 MiB, audio 8 MiB, PDF streams at
  4 MiB), image decode allocation at 64 MiB and image sides at 8192 px (SVG draw budget
  64 MiB), Office archive expansion at 64 MiB total (32 MiB per entry, 256 KiB extracted
  text), and response messages at 64 MiB. A PDF worker requests page 1 first so it appears
  right away, then pages 2 to 100 in the background.
- Markdown previews are parsed once on the text worker with `pulldown-cmark` and drawn from
  the parsed blocks (headings, lists, quotes, tables, code blocks, inline styles), wrapped to
  the pane width and capped at a readable 760 px, with table cells wrapped to their column
  width. Fenced code blocks are highlighted with syntect on the same worker, so redraws reuse
  the spans.
- Main Miller columns read and sort folders on worker threads through the listing queue and cache;
  folder previews and the side pane use their own small worker cache.
- Copy, move, delete, Trash and content search run on worker threads; the UI shows progress and
  polls results. Folder copies fan out on several threads across destination folders, use a
  temporary sibling and rename when replacing a file, and merge existing folders. Search walks
  folders in parallel, cancels stale searches, skips build/cache folders and scores ASCII names
  without allocating. Modal paste conflict choices and folder merge decisions happen after the
  worker starts, so a large copy does not freeze the frame.

## Fixtures to try

| Fixture | Look for |
| --- | --- |
| 100,000 entries in one folder | scroll smoothness, time to first paint, memory |
| 2,000 JPEGs | thumbnail fill-in while scrolling, cache eviction, disk cache reuse on second visit |
| PDF / RAW / video / audio / Office files | helper latency, 3 s timeout (8 s PDF), "Preview not isolated" notice |
| 8 folders deep, 50 files each | column switch time, horizontal scroll |
| 1 GiB copy to another volume | UI responsiveness, progress, cancel and retry |
| 500,000-item tree, `Ctrl+K` search | search latency (bounded at 8,000 folders visited) |

## Measuring

```sh
cargo build --release -p nimbus
# macOS
sample target/release/nimbus 5 -file /tmp/profile.txt
# Linux
perf record -g target/release/nimbus
```
