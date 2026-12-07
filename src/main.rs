//! SigmaOS-packages-kit — package cache & dependency-graph CLI.
//!
//! State: $XDG_DATA_HOME/sigmaos/packages.json (or --file PATH)
//!
//!   add <name> <version> [--arch A] [--section S] [--desc D]
//!       [--size KB] [--maintainer M] [--depends a,b,c] [--conflicts a,b]
//!   list | get <name> | remove <name>
//!   deps <name>          transitive dependency closure
//!   plan                  dependency-ordered install plan for whole cache
//!   check                 cache coherency
//!   state                 cache state + generation

use sigmaos_packages_kit::{
    Architecture, DepGraph, PackageBuilder, PackageCache, Section, Version,
};
use std::path::PathBuf;
use std::process::ExitCode;

fn state_path() -> PathBuf {
    std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share")
        })
        .join("sigmaos/packages.json")
}

fn opt(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|p| args.get(p + 1))
        .cloned()
}

fn split_list(s: &str) -> Vec<String> {
    s.split(',')
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut path = state_path();
    let mut rest = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--file" && i + 1 < args.len() {
            path = PathBuf::from(&args[i + 1]);
            i += 2;
        } else {
            rest.push(args[i].clone());
            i += 1;
        }
    }
    if rest.is_empty() {
        eprintln!("usage: packages-kit add|list|get|remove|deps|plan|check|state ...");
        return ExitCode::from(2);
    }
    let fail = |e: String| {
        eprintln!("error: {e}");
        ExitCode::FAILURE
    };
    let mut cache = match std::fs::read_to_string(&path)
        .ok()
        .and_then(|_| PackageCache::load_from(&path).ok())
    {
        Some(c) => c,
        None => PackageCache::new(),
    };
    let persist = |c: &PackageCache| -> Result<(), String> {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        c.save_to(&path).map_err(|e| e.to_string())
    };
    // Build dep graph from cached packages' depends fields.
    let graph = |c: &PackageCache| -> DepGraph {
        let mut g = DepGraph::new();
        for p in c.packages() {
            g.add_deps(p.name.clone(), p.depends.clone());
        }
        g
    };
    let code = match rest[0].as_str() {
        "add" => {
            let (Some(name), Some(ver)) = (rest.get(1), rest.get(2)) else {
                return ExitCode::from(2);
            };
            let version = Version::parse(ver).unwrap_or_else(|_| Version::new(ver.clone()));
            let mut b = PackageBuilder::new()
                .name(name.clone())
                .version(version)
                .description(opt(&rest, "--desc").unwrap_or_default())
                .maintainer(opt(&rest, "--maintainer").unwrap_or_default());
            if let Some(a) = opt(&rest, "--arch") {
                b = b.arch(Architecture::parse(&a));
            }
            if let Some(s) = opt(&rest, "--section") {
                b = b.section(Section::parse(&s));
            }
            if let Some(kb) = opt(&rest, "--size").and_then(|s| s.parse().ok()) {
                b = b.installed_size_kb(kb);
            }
            if let Some(d) = opt(&rest, "--depends") {
                b = b.depends(split_list(&d));
            }
            if let Some(cf) = opt(&rest, "--conflicts") {
                b = b.conflicts(split_list(&cf));
            }
            match b.build() {
                Ok(pkg) => {
                    cache.insert(pkg);
                    match persist(&cache) {
                        Ok(()) => {
                            println!("added {}", cache.sorted_names().len());
                            ExitCode::SUCCESS
                        }
                        Err(e) => fail(e),
                    }
                }
                Err(e) => fail(e.to_string()),
            }
        }
        "list" => {
            for p in cache.packages() {
                println!(
                    "{:<24} {:<18} {:<10} {}",
                    p.name,
                    p.version.to_string(),
                    p.arch,
                    p.description
                );
            }
            println!(
                "-- {} package(s), state={}, gen={}",
                cache.len(),
                cache.state(),
                cache.generation()
            );
            ExitCode::SUCCESS
        }
        "get" => {
            let Some(n) = rest.get(1) else {
                return ExitCode::from(2);
            };
            match cache.get(n) {
                Some(p) => {
                    println!("{}", p);
                    println!(
                        "  arch={} section={:?} size={}KB maintainer={}",
                        p.arch, p.section, p.installed_size_kb, p.maintainer
                    );
                    println!(
                        "  depends: {}",
                        if p.depends.is_empty() {
                            "-".into()
                        } else {
                            p.depends.join(", ")
                        }
                    );
                    println!(
                        "  conflicts: {}",
                        if p.conflicts.is_empty() {
                            "-".into()
                        } else {
                            p.conflicts.join(", ")
                        }
                    );
                    ExitCode::SUCCESS
                }
                None => fail(format!("package '{n}' not in cache")),
            }
        }
        "remove" => {
            let Some(n) = rest.get(1) else {
                return ExitCode::from(2);
            };
            match cache.remove(n) {
                Ok(_) => match persist(&cache) {
                    Ok(()) => {
                        println!("removed {n}");
                        ExitCode::SUCCESS
                    }
                    Err(e) => fail(e),
                },
                Err(e) => fail(e.to_string()),
            }
        }
        "deps" => {
            let Some(n) = rest.get(1) else {
                return ExitCode::from(2);
            };
            let g = graph(&cache);
            let deps = g.transitive_deps(n);
            if deps.is_empty() {
                println!("{n}: no dependencies");
            }
            for d in deps {
                println!("{d}");
            }
            ExitCode::SUCCESS
        }
        "plan" => {
            let g = graph(&cache);
            match g.install_order() {
                Ok(order) => {
                    for (i, p) in order.iter().enumerate() {
                        println!("{:3}. {p}", i + 1);
                    }
                    println!("-- {} package(s) in dependency order", order.len());
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e.to_string()),
            }
        }
        "check" => match cache.check_coherency() {
            Ok(()) => {
                println!("cache coherent");
                ExitCode::SUCCESS
            }
            Err(e) => fail(e.to_string()),
        },
        "state" => {
            println!(
                "state={} generation={} packages={}",
                cache.state(),
                cache.generation(),
                cache.len()
            );
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("unknown command: {}", rest[0]);
            ExitCode::from(2)
        }
    };
    code
}
