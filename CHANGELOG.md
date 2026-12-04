# Changelog

All notable changes to `media-library-for-rust-laravel` are documented in this file. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## Unreleased

### Added

- Media buckets on any host model (`HasMedia`), global media and drafts, with the PHP twin's `media` and `media_uploads` tables.
- Adding from paths, bytes, base64, disks and guarded remote URLs; content sniffing, safe file names, checksums and deduplication.
- Image variants (fit, format, quality, background, sharpen, responsive widths), queued or immediate, with ThumbHash/BlurHash placeholders.
- Attach, copy, move, move to another disk, replace, delete, clear, prune drafts, storage usage and integrity checks.
- Public, CDN and temporary URLs, and a signed stream route for private media.
- Direct uploads (single PUT) with adoption, abort and pruning; adoption of files already on a disk.
- The remote URL guard, its DNS fake and the `SafeRemoteUrl` validation rule.
- `media:*` commands, events, the `GenerateVariantsJob`, the `media_library()` helper and `MediaLibraryFake`.
