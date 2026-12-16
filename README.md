<!-- roundly-hero:start -->
<p align="center">
  <a href="https://roundly-consulting.com/open-source/docs/media-library-for-rust-laravel?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=media-library-for-rust-laravel">
    <img src="https://raw.githubusercontent.com/roundly-consulting/media-library-for-rust-laravel/main/art/hero.png" alt="Media Library for Rust Laravel — Roundly open source" width="100%">
  </a>
</p>
<!-- roundly-hero:end -->

<!-- roundly-badges:start -->
<p align="center">
  <a href="https://crates.io/crates/media-library-for-rust-laravel"><img src="https://img.shields.io/crates/v/media-library-for-rust-laravel?style=flat-square&label=release" alt="Latest release"></a>
  <a href="https://docs.rs/media-library-for-rust-laravel"><img src="https://img.shields.io/docsrs/media-library-for-rust-laravel?style=flat-square&label=docs.rs" alt="docs.rs"></a>
  <a href="https://github.com/roundly-consulting/media-library-for-rust-laravel/actions/workflows/run-tests.yml"><img src="https://img.shields.io/github/actions/workflow/status/roundly-consulting/media-library-for-rust-laravel/run-tests.yml?branch=main&style=flat-square&label=tests" alt="Tests"></a>
  <a href="https://github.com/roundly-consulting/media-library-for-rust-laravel/actions/workflows/lint.yml"><img src="https://img.shields.io/github/actions/workflow/status/roundly-consulting/media-library-for-rust-laravel/lint.yml?branch=main&style=flat-square&label=lint" alt="Lint"></a>
  <a href="https://donate.stripe.com/dRmeVe8FX5PF1Qd9pXcEw00"><img src="https://img.shields.io/badge/donate-support%20our%20open%20source-F24E29?style=flat-square&logo=stripe&logoColor=white" alt="Donate"></a>
  <a href="https://www.patreon.com/cw/roundly"><img src="https://img.shields.io/badge/patreon-become%20a%20patron-F96854?style=flat-square&logo=patreon&logoColor=white" alt="Patreon"></a>
  <a href="https://roundly-consulting.com/support-us?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=media-library-for-rust-laravel#crypto"><img src="https://img.shields.io/badge/crypto-BTC%20%C2%B7%20ETH%20%C2%B7%20BNB%20%C2%B7%20SOL-F7931A?style=flat-square&logo=bitcoin&logoColor=white" alt="Crypto"></a>
</p>
<!-- roundly-badges:end -->

# Media Library for Rust Laravel

A media library for Laravel Rust: attach files to your models in named buckets, or store global
media with no owner, on any disk. Image variants, ThumbHash/BlurHash placeholders, private signed
URLs, deduplication, drafts, direct uploads and guarded remote URLs, with the same tables and
wire formats as its PHP twin, [Media Library for Laravel](https://github.com/roundly-consulting/media-library-for-laravel).

## Installation

Requires Rust 1.99 and Laravel Rust 0.3.

```bash
cargo add media-library-for-rust-laravel
```

The crate's `sqlite`, `postgres` and `mysql` features are for its standalone builds, tests and
docs.rs only: your app's own `laravel-rust` driver feature (`database-postgres`, `database-mysql`
or `database-sqlite`) completes the build.

## Usage

Declare the model's buckets once, and register the model with the provider:

```rust
use laravel::Application;
use media_library_for_rust_laravel::{Fit, Format, HasMedia, MediaBucket, MediaBuckets, MediaLibraryServiceProvider, Variant};

impl HasMedia for User {
    fn register_media_buckets(buckets: &mut MediaBuckets) {
        buckets.add(
            MediaBucket::new("avatar")
                .single_file() // a new upload replaces the old one
                .accepts_mime_types(["image/jpeg", "image/png", "image/webp"])
                .register_variants(|variants| {
                    variants.add(Variant::new("thumb").fit(Fit::Crop).width(120).height(120).format(Format::Webp));
                }),
        );
    }
}

Application::configure().with_providers(|providers| {
    providers.add(MediaLibraryServiceProvider::default().model::<User>());
});
```

Then add and read media through the model:

```rust
use media_library_for_rust_laravel::data::AddMedia;

let avatar = user.media();

let media = avatar.add(AddMedia::from_path(upload.path()).to_bucket("avatar")).await?; // validated, stored, thumb rendered

avatar.url("avatar", "").await?;      // the original's URL
avatar.url("avatar", "thumb").await?; // the 120×120 WebP variant
media.placeholder_data_uri();         // a tiny blur-up image to show while it loads
avatar.clear("avatar").await?;        // delete the media and its files
```

<!-- roundly-docs:start -->
## Documentation

The full documentation (configuration, every feature and its API, and testing) lives on our
website: **[roundly-consulting.com/open-source/docs/media-library-for-rust-laravel](https://roundly-consulting.com/open-source/docs/media-library-for-rust-laravel?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=media-library-for-rust-laravel)**

Release notes are in [CHANGELOG.md](CHANGELOG.md). To contribute, see the
[contributing guide](https://github.com/roundly-consulting/.github/blob/main/CONTRIBUTING.md).
<!-- roundly-docs:end -->

<!-- roundly-support:start -->
## Support our work

This crate is free and open source, built and maintained by
[Roundly Consulting](https://roundly-consulting.com/open-source?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=media-library-for-rust-laravel).
If it saves you time, please consider supporting our open-source work — a one-time donation, a
monthly pledge on Patreon or a crypto donation helps fund maintenance, new features and new
packages.

<a href="https://donate.stripe.com/dRmeVe8FX5PF1Qd9pXcEw00"><img src="https://img.shields.io/badge/Donate-Support%20Roundly%20open%20source-F24E29?style=for-the-badge&logo=stripe&logoColor=white" alt="Donate to Roundly open source"></a>
<a href="https://www.patreon.com/cw/roundly"><img src="https://img.shields.io/badge/Patreon-Become%20a%20patron-F96854?style=for-the-badge&logo=patreon&logoColor=white" alt="Become a patron on Patreon"></a>
<a href="https://roundly-consulting.com/support-us?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=media-library-for-rust-laravel#crypto"><img src="https://img.shields.io/badge/Crypto-BTC%20%C2%B7%20ETH%20%C2%B7%20BNB%20%C2%B7%20SOL-F7931A?style=for-the-badge&logo=bitcoin&logoColor=white" alt="Donate crypto: BTC, ETH, BNB or SOL"></a>
<!-- roundly-support:end -->

## License

The MIT License (MIT). See [LICENSE.md](LICENSE.md).
