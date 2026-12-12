# Portable project resources and data loading

Status: accepted for the first resource/loading increment, 2026-10-27.

## Document ownership

A project stores resource files as `ResourceUnit { id, path, media_type, data_base64 }`. Paths are canonical relative logical names, independent of the author's filesystem. The serialized document contains bytes rather than machine paths or implicit adjacent folders. Names are unique without case distinctions; identifiers share the document entity namespace. MIME metadata is a bounded type/subtype token. Standard base64 is checked strictly, including padding and trailing bits.

Resources require document version 3 or later. A project with no resources can retain version 1 or 2 when its other features permit. Container choice is independent of the document version.

| Limit | Inline JSON | Large bundle |
| --- | ---: | ---: |
| Resources | 1,024 | 4,096 |
| Decoded size per resource | 16 MiB | 128 MiB |
| Total decoded size | 64 MiB | 512 MiB |
| File size | 128 MiB | 640 MiB |

Large bundles use the `NFLASHB1` container with JSON metadata, a manifest and raw media. An ordinary project that exceeds the JSON size limit after compact serialization can use the same container while retaining its inline resource limits. Only opting in to large bundles raises the resource limits.

Resource payloads use immutable shared `Arc<[u8]>` storage in memory. JSON serialization writes canonical base64. Binary serialization hashes borrowed bytes and copies them directly into the output buffer. Undo reuses unchanged payloads by ID even when resources move. The editor compares model snapshots to detect edits and validates imported resources before applying one history transaction.

## Library and clipboard

The Library contains Resource files alongside Symbols. Authors import one or several local files, edit the logical project path/content type, or remove a file. File reads are bounded before model insertion. Import does not place an image on Stage or add a second graphics renderer; resources are available to scripts and form the storage foundation for later image/audio/video authoring.

Cross-document reuse checks the media type, payload, export settings and video source. A legacy video can store its external path or stream URL in the resource path. If a Library import needs to rename that path, it preserves the original reference in the video metadata. Clipboard transfer rejects conflicting same-path resources before changing the destination. The serialized clipboard limit is 8 MiB.

## Browser service

The shared publication owns one data-loading service. An exact relative resource path resolves embedded bytes first and works when opening the exported HTML directly. Other requests use ordinary browser HTTP(S), CORS and same-origin credential rules. The service supplies the bounded AS3 URLRequest/URLLoader/URLVariables family and AS2 LoadVars profile; supported formats and transport restrictions are stated in COMPATIBILITY.md. Authored URLs never provide access to the author's desktop files.

Callbacks run asynchronously, including embedded resource completion. Each request belongs to a publication generation and operation token. Replacement, cancellation, failure, Restart and disposal prevent late results from updating a new session. Event listeners reuse the existing EventDispatcher rather than a second event system. Binary results use the session ByteArray service with bounded host bulk conversion; their data remains independent of the immutable document resource.

Published HTML carries embedded resources inside the existing bundle and remains self-contained for its embedded content. External requests depend on the requested server and browser access rules. Returning text or bytes does not imply JSON/E4X APIs, BitmapData, media playback, font embedding or a filesystem API.

## Acceptance

Extend the existing project-family runner with one ordinary publication combining embedded text, a binary packet, URL-encoded fields, AS2 callbacks, visible data output, cancellation, an adjacent error and Restart. Exercise an actual local HTTP transport in that same scenario, including supported request bodies; deterministic pending operations verify abandoned-session suppression. Reuse existing core/editor scenarios for resource preservation, atomic conflicts and Undo. One shared regression pass and one aggregate browser pass cover the delivery; no per-method acceptance loops.
