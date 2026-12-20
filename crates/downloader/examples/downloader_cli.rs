// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Small CLI to exercise the direct in-lobby downloader.
//!
//! Examples:
//!   cargo run -p lobby-downloader --example downloader_cli -- springfiles map DeltaSiegeDry /tmp/spring
//!   cargo run -p lobby-downloader --example downloader_cli -- bar-engines 2026.07.04
//!   cargo run -p lobby-downloader --example downloader_cli -- rapid bar:beyond /tmp/spring
//!   cargo run -p lobby-downloader --example downloader_cli -- rapid-download 0123456789abcdef0123456789abcdef repo url /tmp/spring

use std::path::PathBuf;

use lobby_downloader::*;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: downloader_cli <springfiles|rapid|rapid-download|rapid-search> ...");
        std::process::exit(2);
    }
    let result: Result<(), String> = match args[0].as_str() {
        "springfiles" => {
            let cat = args.get(1).map(|s| s.as_str()).unwrap_or("map");
            let query = args.get(2).map(|s| s.as_str()).unwrap_or("");
            let root = PathBuf::from(args.get(3).map(|s| s.as_str()).unwrap_or("/tmp/spring"));
            search_springfiles(query, Some(cat)).and_then(|results| {
                for (i, r) in results.iter().take(10).enumerate() {
                    println!(
                        "{i}: {} [{}] {} bytes md5={} mirrors={:?}",
                        r.name, r.filename, r.size, r.md5, r.mirrors
                    );
                }
                let Some(first) = results.first() else {
                    return Err("no results".into());
                };
                let mut last = 0u64;
                let path = download_springfiles_result(
                    first,
                    &root,
                    &mut |p| {
                        if p.bytes.saturating_sub(last) >= 256 * 1024 {
                            last = p.bytes;
                            eprintln!("  {} / {:?}", p.bytes, p.total);
                        }
                    },
                    None,
                )?;
                println!("downloaded {}", path.display());
                Ok(())
            })
        }
        "extract" => (|| -> Result<(), String> {
            let archive = args
                .get(1)
                .map(PathBuf::from)
                .ok_or_else(|| "missing archive".to_string())?;
            let dest = args
                .get(2)
                .map(PathBuf::from)
                .ok_or_else(|| "missing dest".to_string())?;
            extract_archive(&archive, &dest)?;
            println!("extracted to {}", dest.display());
            Ok(())
        })(),
        "bar-engines" => {
            let query = args.get(1).map(|s| s.as_str()).unwrap_or("");
            search_bar_engines(query).map(|results| {
                for (i, r) in results.iter().take(20).enumerate() {
                    println!("{i}: {} [{}] {} bytes {}", r.name, r.filename, r.size, r.mirrors[0]);
                }
                println!("total {} results", results.len());
            })
        }
        "rapid" | "rapid-search" => {
            let query = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let root = PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("/tmp/spring"));
            search_rapid(&root, query, false).map(|pkgs| {
                for (i, p) in pkgs.iter().take(15).enumerate() {
                    println!("{i}: [{}] {} hash={} depends={:?}", p.repo, p.name, p.hash, p.depends);
                }
                println!("total {} results", pkgs.len());
            })
        }
        "rapid-download" => {
            let hash = args.get(1).cloned().unwrap_or_default();
            let repo = args.get(2).cloned().unwrap_or_default();
            let url = args.get(3).cloned().unwrap_or_default();
            let root = PathBuf::from(args.get(4).map(|s| s.as_str()).unwrap_or("/tmp/spring"));
            let pkg = RapidPackage {
                repo: repo.clone(),
                short_name: repo,
                hash,
                name: format!("cli package from {url}"),
                depends: String::new(),
                base_url: url,
            };
            let mut last = 0u64;
            download_rapid_package(
                &root,
                &pkg,
                &mut |p| {
                    if p.bytes.saturating_sub(last) >= 256 * 1024 {
                        last = p.bytes;
                        eprintln!("  {} / {:?}", p.bytes, p.total);
                    }
                },
                None,
            )
            .map(|()| println!("downloaded rapid package {} into {}", pkg.hash, root.display()))
        }
        other => Err(format!("unknown command {other}")),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
