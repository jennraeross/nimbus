# Performance backlog

Changes adapted from the comparison with
[rustyfiles](https://github.com/gelenmedya/rustyfiles). Items are in priority order.

Status notes are updated as each item lands.

- [x] **1. Parallel copy engine with atomic replace**
  Copy a folder tree on several worker threads, spread across destination folders.
  On replace, write to a temporary name in the destination folder and rename it over
  the target. Merge existing folders instead of deleting them first.
- [x] **2. Parallel search and fast scoring**
  Search directory trees in parallel, stop stale searches, skip build and cache
  folders, and score ASCII names without allocating per candidate.
- [x] **3. Listing cache that re-sorts without a disk read**
  Cache the raw listing per folder and hidden-file setting. Re-sort cached rows for a
  new sort rule. Cancel stale worker reads between directory entries.
- [x] **4. Thumbnail disk cache with compact files**
  Store opaque thumbnails as JPEG q85 and transparent thumbnails as QOI (lossless).
  Put the full cache key in each file so a hash collision cannot return the wrong
  image. Renew the file time on a cache hit, and trim the cache during writes as well
  as at start.
- [x] **5. Thumbnail memory cache with a byte budget and LRU**
  Limit memory by bytes (64 MiB) instead of only a texture count. Refresh the LRU
  position on every hit.
- [x] **6. Image preview worker pool with priority and stale-work dropping**
  Replace one thread per image decode with a small worker pool and a priority queue.
  Give Quick Look and large previews priority over grid thumbnails. Drop duplicate
  and superseded jobs before decoding.
- [x] **7. Native preview cache keyed by file stamp**
  Include modification time and size in the native preview cache key, so an edited
  file is sent to the helper again.
- [x] **8. RAW range-read embedded previews**
  Read a small head, parse TIFF/EXIF directories, choose the smallest embedded JPEG
  that covers the requested size, and read only that byte range. Keep a streaming
  scan fallback for RAW files without directory entries in the head.
- [x] **9. JPEG embedded previews through EXIF/MPF**
  Read the head of a JPEG, parse EXIF and MPF preview offsets, and decode an
  embedded preview when it covers the requested size. Fall back to the main image.
- [x] **10. Fast bilinear resize for previews**
  Replace `image::imageops::thumbnail` with a bilinear downscaler for decoded RGBA
  in the helper and the UI preview cache.
- [x] **11. One helper process per PDF document**
  Keep one sandboxed helper process and one PDF read for all pages of a document.
  Request page 1 first, then the rest in order over the same pipes.

## Not planned

- Windows `FindFirstFileExW` and macOS `getattrlistbulk` directory APIs need
  `unsafe`, and the workspace denies `unsafe_code`.
- The standalone DirectLook process, Windows WIC codecs and shell preview handlers,
  and the rustyfiles video engine are tied to another stack.
