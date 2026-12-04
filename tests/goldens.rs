//! The PHP twin's contract fixtures, copied byte-identical by `./parity.sh --rust`.

mod common;

use std::sync::Arc;

use laravel::testing::prelude::*;
use media_library_for_rust_laravel::imaging::placeholders;
use media_library_for_rust_laravel::remote::resolver::{DnsFake, HostResolver};
use media_library_for_rust_laravel::remote::{networks, redirect};
use media_library_for_rust_laravel::support::file_names;
use media_library_for_rust_laravel::{MediaError, media_library};
use serde_json::Value;
use sha2::{Digest, Sha256};

const DIR: &str = env!("CARGO_MANIFEST_DIR");

fn contract(name: &str) -> Value {
    testing_for_rust_laravel::goldens::json(DIR, &format!("contract/{name}"))
}

fn strings(value: &Value) -> Vec<String> {
    let mut list: Vec<String> = value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    list.sort();
    list
}

fn sorted(list: &[&str]) -> Vec<String> {
    let mut list: Vec<String> = list.iter().map(|item| (*item).to_owned()).collect();
    list.sort();
    list
}

#[test]
fn the_blocked_lists_match() {
    let contract = contract("blocked-networks.json");
    assert_eq!(contract["version"], 1);
    assert_eq!(sorted(networks::BLOCKED), strings(&contract["blocked_ranges"]));
    assert_eq!(
        sorted(networks::BLOCKED_HOSTNAMES),
        strings(&contract["blocked_hostnames"])
    );
    assert_eq!(
        sorted(networks::BLOCKED_HOSTNAME_SUFFIXES),
        strings(&contract["blocked_hostname_suffixes"])
    );
    let embedding: Vec<(String, u64)> = contract["ipv4_embedding"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            (
                entry["range"].as_str().unwrap_or_default().to_owned(),
                entry["offset"].as_u64().unwrap_or(0),
            )
        })
        .collect();
    let ours: Vec<(String, u64)> = networks::IPV4_EMBEDDING
        .iter()
        .map(|(range, offset)| ((*range).to_owned(), *offset as u64))
        .collect();
    assert_eq!(ours, embedding);
    let statuses: Vec<u64> = contract["redirect_statuses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .collect();
    assert_eq!(
        redirect::STATUSES
            .iter()
            .map(|status| u64::from(*status))
            .collect::<Vec<_>>(),
        statuses
    );
}

#[test]
fn every_contract_address_gets_its_verdict() {
    let contract = contract("blocked-networks.json");
    let vectors = contract["addresses"].as_array().cloned().unwrap_or_default();
    assert!(vectors.len() >= 100);
    for vector in vectors {
        let address = vector["address"].as_str().unwrap_or_default();
        assert_eq!(
            networks::is_private(address),
            vector["blocked"].as_bool().unwrap_or(false),
            "{address}"
        );
    }
}

#[test]
fn every_contract_redirect_resolves_the_same_way() {
    let contract = contract("blocked-networks.json");
    for vector in contract["redirects"].as_array().cloned().unwrap_or_default() {
        let (base, location) = (
            vector["base"].as_str().unwrap_or_default(),
            vector["location"].as_str().unwrap_or_default(),
        );
        match redirect::resolve(base, location) {
            Ok(next) => assert_eq!(Some(next.as_str()), vector["next"].as_str(), "{base} + {location}"),
            Err(refused) => {
                assert!(vector["next"].is_null(), "{base} + {location} refused: {refused}");
                assert_eq!(
                    Some(refused.reason().as_str()),
                    vector["refused"].as_str(),
                    "{base} + {location}"
                );
            }
        }
    }
}

#[laravel::test(app = common::create)]
async fn every_contract_url_gets_its_verdict(app: Application) -> laravel::Result<()> {
    let contract = contract("blocked-networks.json");
    let mut dns = DnsFake::new();
    for (host, addresses) in contract["dns"].as_object().cloned().unwrap_or_default() {
        dns = dns.resolve(&host, strings(&addresses));
    }
    app.swap_as(Arc::new(dns) as Arc<dyn HostResolver>);
    let library = media_library().await?;
    let mut verdicts = Vec::new();
    for vector in contract["urls"].as_array().cloned().unwrap_or_default() {
        let url = vector["url"].as_str().unwrap_or_default();
        let verdict = match library.vet_url(url).await {
            Ok(_) => "ok".to_owned(),
            Err(MediaError::Remote(failed)) => failed.reason().as_str().to_owned(),
            Err(other) => panic!("{url}: {other}"),
        };
        assert_eq!(Some(verdict.as_str()), vector["verdict"].as_str(), "{url}");
        verdicts.push(verdict);
        assert!(library.is_private_address("10.0.0.1"));
    }
    verdicts.sort();
    verdicts.dedup();
    assert_eq!(
        verdicts,
        [
            "blocked",
            "credentials",
            "invalid_url",
            "non_canonical_host",
            "ok",
            "port",
            "scheme",
            "unresolved"
        ]
    );
    Ok(())
}

fn vector_image(width: u32, height: u32, alpha: bool) -> placeholders::RgbaImage {
    let image = image::RgbaImage::from_fn(width, height, |x, y| {
        let channel = |value: u32| u8::try_from(value).unwrap_or(u8::MAX);
        image::Rgba([
            channel(255 * x / (width - 1)),
            channel(255 * y / (height - 1)),
            channel(255 * (x + y) / (width + height - 2)),
            if alpha {
                channel(255 - 200 * x / (width - 1))
            } else {
                255
            },
        ])
    });
    placeholders::RgbaImage {
        width: width as usize,
        height: height as usize,
        pixels: image.into_raw(),
    }
}

fn sha256(bytes: &[u8]) -> String {
    use std::fmt::Write;
    Sha256::digest(bytes).iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

#[test]
fn placeholders_match_the_php_encoders_and_decoders() {
    let contract = contract("placeholders.json");
    let vectors = contract["vectors"].as_array().cloned().unwrap_or_default();
    assert_eq!(vectors.len(), 4);
    for vector in vectors {
        let (width, height) = (
            u32::try_from(vector["width"].as_u64().unwrap_or(0)).unwrap_or(0),
            u32::try_from(vector["height"].as_u64().unwrap_or(0)).unwrap_or(0),
        );
        let image = vector_image(width, height, vector["alpha"].as_bool().unwrap_or(false));
        let label = format!("{width}x{height}");

        let thumbhash = placeholders::thumbhash(&image);
        assert_eq!(
            Some(thumbhash.as_str()),
            vector["thumbhash"].as_str(),
            "thumbhash {label}"
        );
        assert_eq!(
            Some(placeholders::blurhash(&image).as_str()),
            vector["blurhash"].as_str(),
            "blurhash {label}"
        );
        assert_eq!(
            Some(placeholders::blurhash_with(&image, 3, 3).as_str()),
            vector["blurhash_3x3"].as_str(),
            "blurhash 3x3 {label}"
        );

        let decoded = placeholders::thumbhash_to_rgba(&thumbhash);
        assert_eq!(
            decoded.width as u64,
            vector["thumbhash_decoded"]["width"].as_u64().unwrap_or(0),
            "{label}"
        );
        assert_eq!(
            decoded.height as u64,
            vector["thumbhash_decoded"]["height"].as_u64().unwrap_or(0),
            "{label}"
        );
        assert_eq!(
            Some(sha256(&decoded.pixels).as_str()),
            vector["thumbhash_decoded"]["sha256"].as_str(),
            "{label}"
        );

        let blurred = placeholders::blurhash_to_rgba(vector["blurhash"].as_str().unwrap_or_default(), 8, 6);
        assert_eq!(
            Some(sha256(&blurred.pixels).as_str()),
            vector["blurhash_decoded_8x6"].as_str(),
            "{label}"
        );
    }
}

#[test]
fn file_names_match_the_php_rules() {
    let contract = contract("file-names.json");
    for (key, rule) in [
        (
            "sanitize",
            (|name: &str| Value::from(file_names::sanitize(name))) as fn(&str) -> Value,
        ),
        ("extension_of", |name| {
            file_names::extension_of(name).map_or(Value::Null, Value::from)
        }),
        ("display_name", |name| Value::from(file_names::display_name(name))),
    ] {
        let vectors = contract[key].as_array().cloned().unwrap_or_default();
        assert_eq!(vectors.len(), 20, "{key}");
        for vector in vectors {
            let name = vector["in"].as_str().unwrap_or_default();
            assert_eq!(rule(name), vector["out"], "{key}({name:?})");
        }
    }
    let conform = contract["conform"].as_array().cloned().unwrap_or_default();
    assert_eq!(conform.len(), 70);
    for vector in conform {
        let (name, mime) = (vector["name"].as_str().unwrap_or_default(), vector["mime"].as_str());
        assert_eq!(
            Some(file_names::conform(name, mime).as_str()),
            vector["out"].as_str(),
            "conform({name:?}, {mime:?})"
        );
    }
}
