# Changelog

All notable changes to `media-library-for-rust-laravel` are documented in this file. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## 0.2.0 - 2026-12-17

### Added

- Files an add, a `replace` or an adoption wrote inside a host transaction that rolls back are deleted
  once the rollback is known, as in the PHP twin (Laravel Rust 0.4's transaction observers; the delete
  runs in the background). `media:clean --orphans` stays for what that cleanup misses: a process that
  exits first, or a transaction whose outcome is unknown.

### Changed

- Builds on Laravel Rust 0.4 (`laravel-rust = "0.4"`) and package-toolkit 0.2.
- **Breaking:** `MediaUpload::id` is `laravel::str::Ulid` (the toolkit's `LowerUlid` is gone). It still
  stores and prints lower case, as PHP's `HasUlids`.

## 0.1.0 - 2026-12-16

### Added

- Media buckets on any host model (`HasMedia`), global media and drafts, with the PHP twin's `media` and `media_uploads` tables.
- Adding from paths, bytes, base64, disks and guarded remote URLs; content sniffing, safe file names, checksums and deduplication.
- Image variants (fit, format, quality, background, sharpen, responsive widths), queued or immediate, with ThumbHash/BlurHash placeholders.
- Attach, copy, move, move to another disk, replace, delete, clear, prune drafts, storage usage and integrity checks.
- Public, CDN and temporary URLs, and a signed stream route for private media.
- `HasMedia::resolve_media_bucket`: buckets a model builds at runtime (one per database row), with their rules and variants.
- Direct uploads (single PUT) with adoption, abort and pruning; adoption of files already on a disk.
- The remote URL guard, its DNS fake and the `SafeRemoteUrl` validation rule.
- `media:*` commands, events, the `GenerateVariantsJob`, the `media_library()` helper and `MediaLibraryFake`.
- `trash` / `restore` and `Media::not_trashed()` / `only_trashed()`; trashed rows leave every read PHP's soft-delete scope covers.
- `srcset` and `responsive_image`, the `UrlGenerator` and `DeduplicationScope` seams, and `ModelMedia::delete`.
- `HasMedia::register_media_buckets_with`: buckets built from the application's settings, in `register`.
- `RefKey` and `async_trait` are re-exported next to `ModelRef`, so hosts need no toolkit line.
- SHA-3 checksums (`sha3-256`, `sha3-384`, `sha3-512`), with the same hex as PHP's `hash()`.
- `sweep_orphans(OrphanSweep)` and `media:clean --orphans {--older-than=} {--disk=} {--dry-run}`: removes
  files a rolled-back host transaction left under `{uuid}/` directories (Laravel Rust has no after-rollback
  hook). `media:clean --dry-run` reports the variant pass too.

### Changed

- Builds on Laravel Rust 0.3 (`laravel-rust = "0.3"`): migrations take `Transaction`.
- `MediaUpload::id` is a `LowerUlid`: tickets are stored and looked up lower case, as PHP's `HasUlids` stores
  them, so a ticket either twin issued is found by its token.
- Responsive variants are named `responsive-{width}`, as the PHP twin stores them.
- `replace` writes the new bytes to a new path and releases the old file and variants after the commit.
- An owner whose model isn't registered is refused with `UnknownModel`; the unused `DirectUploadCrossDisk` and
  `InvalidVisibility` errors are gone.
- Dimensions are read from the image header, past the pixel cap.

### Fixed

- `media_library()` returns an error outside a running application, and the settings read
  there are the defaults, instead of panicking.
- Only a canonical integer owner key (`"5"`) reads back as an integer; `"05"` stays a string key.
- The remote time budget covers the response body, and a huge budget no longer panics.
- `vet_url` and `SafeRemoteUrl` refuse private targets whatever `MEDIA_REMOTE_BLOCK_PRIVATE_NETWORKS` says.
- A failed adoption leaves no media row and the ticket can be adopted again.
- The direct-upload switch stops adopting and aborting tickets; a ticket's declared type is checked against the bucket.
- Drafts use their owner's bucket rules, disk and visibility.
- The single-file sweep deletes under the owner's lock and no longer swallows its lock error.
- A rolled-back `replace` keeps the old bytes; adoption and disk sources read with the size cap enforced.
- Base64 input with line breaks or without padding is accepted; the size cap is checked before decoding.
- The fake refuses what the manager refuses.
- `responsive_widths(None)` no longer panics outside an application: the config ladder is read when the variants are resolved.
- Adopting a direct upload deletes its staged object only once the adoption commits, so a ticket a host transaction rolls back can be adopted again; a failed adoption or replace deletes the files it wrote.
- `--ids` on `media:regenerate`, `media:verify` and `media:backfill-variant-sizes` matches nothing when no value is an id, instead of every media.
- `MediaLibraryFake` spends a bound draft's token and dates a draft's expiry, `attach` answers a new media, and the ticket calls run the real checks: the uploads switch, the token's shape, the pending quota, the disk and the adoptable prefixes.
- The minutes settings (`MEDIA_DRAFTS_TTL`, `MEDIA_DIRECT_UPLOADS_TTL`, `MEDIA_DIRECT_UPLOADS_PRUNE_GRACE`, `MEDIA_TEMPORARY_URL_DEFAULT_LIFETIME`) stop the app at boot past 100 years (`MAX_MINUTES`) instead of panicking when used.
- `VariantHasBeenGenerated` carries a media that already holds the variant's record.
- A draft's queued variants are queued when it is bound, instead of into a job that finds no owner and renders nothing.
