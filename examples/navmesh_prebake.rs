//! Bake and cache every retail level's navmeshes ahead of play, as the game
//! would on entering each level, so no first entry waits for a bake:
//!
//! cargo run --release --features tools --example navmesh_prebake -- --retail <dir>

use std::sync::atomic::{AtomicUsize, Ordering};

use clap::Parser;

use rizzardry::game::world::navigation::asset::{CACHE, NavmeshLoader, cache_stem, collision_key};
use rizzardry::game::world::navigation::bake::SIZE_CLASSES;
use rizzardry::retail::files::RetailFiles;
use rizzardry::retail::navmesh::level_collision;

#[derive(clap::Parser)]
#[command(about = "Bake and cache every retail level's navmeshes ahead of play.")]
struct Args {
    /// The Wizardry 8 installation directory.
    #[arg(long, env = "RIZZARDRY_RETAIL")]
    retail: std::path::PathBuf,
}

fn main() {
    let args = Args::parse();
    let files = RetailFiles::open(&args.retail).expect("a Wizardry 8 installation");
    let loader = NavmeshLoader {
        cache: bevy::asset::io::file::FileAssetReader::get_base_path().join(CACHE),
    };
    let work: Vec<_> = files.names().filter(|name| name.ends_with(".pvl")).collect();
    let total = work.len() * SIZE_CLASSES.len();
    let read = |name: &str| {
        files
            .read(name)
            .ok_or_else(|| format!("{name}: missing"))
            .and_then(|bytes| bytes.map_err(|e| e.to_string()))
    };
    let collision = |level: &str| {
        let oct = level.strip_suffix(".pvl").unwrap().to_owned() + ".oct";
        level_collision(&read(&oct)?, &read(level)?).map_err(|e| e.to_string())
    };
    let (next, failed) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some(&level) = work.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let mesh = collision(level).map(|mesh| (collision_key(&mesh), mesh));
                    for class in 0..SIZE_CLASSES.len() {
                        let path = cache_stem(level.as_ref(), class);
                        let result = match &mesh {
                            Ok((key, mesh)) => loader
                                .navmesh(level.as_ref(), class, mesh, *key)
                                .map_err(|e| e.to_string()),
                            Err(error) => Err(error.clone()),
                        };
                        match result {
                            Ok(_) => println!("{}", path.display()),
                            Err(error) => {
                                failed.fetch_add(1, Ordering::Relaxed);
                                println!("{}: FAILED: {error}", path.display());
                            }
                        }
                    }
                }
            });
        }
    });
    let failed = failed.into_inner();
    println!("{} of {total} navmeshes cached", total - failed);
    if failed > 0 {
        std::process::exit(1);
    }
}
