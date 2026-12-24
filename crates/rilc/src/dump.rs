use mchprs_redpiler::passes::{build_pass_pipeline, PassRegistry};
use mchprs_redpiler::ril::dump_graph;
use mchprs_redpiler::{CompilerInput, CompilerOptions, TaskMonitor};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::Arc;

/// Runs the redpiler pass pipeline on a schematic and writes the resulting
/// circuit as RIL text, either to `output_path` or to stdout.
pub fn dump(
    schematic_path: &Path,
    output_path: &Option<PathBuf>,
    circuit_name: &str,
    options: &CompilerOptions,
) {
    let Some((world, bounds)) = crate::schematic_world(schematic_path) else {
        process::exit(1);
    };

    let registry = PassRegistry::default();
    let pass_pipeline = match &options.passes {
        Some(passes) => match crate::parse_pass_pipeline(&registry, passes) {
            Some(pipeline) => pipeline,
            None => process::exit(1),
        },
        None => build_pass_pipeline(&registry, options),
    };

    let input = CompilerInput {
        world: &world,
        bounds,
        ticks: &[],
    };

    let monitor = Arc::new(TaskMonitor::default());
    let graph = pass_pipeline.run_passes(options, &input, Default::default(), monitor);

    let mut result = String::new();
    dump_graph(&mut result, &graph, circuit_name).unwrap();
    result.push('\n');

    match output_path {
        Some(path) => {
            if let Err(err) = fs::write(path, &result) {
                eprintln!("error: failed to write output file: {}", err);
                process::exit(1);
            }
        }
        None => {
            if let Err(err) = std::io::stdout().write_all(result.as_bytes()) {
                eprintln!("error: failed to write to stdout: {}", err);
                process::exit(1);
            }
        }
    }
}

/// Derives a circuit name from a schematic path. RIL identifiers may only
/// contain alphanumerics and underscores.
pub fn circuit_name_for(path: &Path) -> String {
    let mut stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("circuit")
        .to_owned();
    // file_stem only strips the last extension, so peel ".gz" and ".schem"/".schematic" too
    for suffix in [".gz", ".schem", ".schematic"] {
        if stem.len() > suffix.len() && stem.to_ascii_lowercase().ends_with(suffix) {
            stem.truncate(stem.len() - suffix.len());
        }
    }
    let sanitized: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() || sanitized.chars().all(|c| c == '_') {
        "circuit".to_owned()
    } else {
        sanitized
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mchprs_blocks::blocks::Block;
    use mchprs_blocks::BlockPos;
    use mchprs_schematic::{create_clipboard, save_schematic};
    use mchprs_world::testing::TestWorld;
    use mchprs_world::World;

    /// Writes a single-block lever schematic whose file `Offset` tag equals `offset`.
    fn write_test_schematic(tag: &str, offset: BlockPos) -> PathBuf {
        let mut world = TestWorld::new(4, 4, 4);
        let lever = Block::from_name("minecraft:lever").unwrap();
        let pos = BlockPos::new(20, 32, 20);
        world.set_block_raw(pos, lever.get_id());
        // create_clipboard stores offset = origin - start, and save_schematic
        // writes Offset = -offset, so the file Offset tag ends up being `origin - pos`.
        let clipboard = create_clipboard(&mut world, origin_for(offset), pos, pos);
        let path =
            std::env::temp_dir().join(format!("rilc_dump_test_{}_{}.schem", tag, process::id()));
        save_schematic(&path, &clipboard).unwrap();
        path
    }

    /// Picks a clipboard origin such that the saved file Offset tag equals `offset`.
    /// create_clipboard stores `offset = origin - start` and save_schematic writes
    /// `Offset = -offset`, so the origin must be `pos - offset`.
    fn origin_for(offset: BlockPos) -> BlockPos {
        BlockPos::new(20 - offset.x, 32 - offset.y, 20 - offset.z)
    }

    #[test]
    fn schematic_world_preserves_absolute_coordinates() {
        let path = write_test_schematic("abs", BlockPos::new(20, 32, 20));
        let (world, bounds) = crate::schematic_world(&path).unwrap();
        assert_eq!(
            bounds,
            (BlockPos::new(20, 32, 20), BlockPos::new(20, 32, 20))
        );
        let lever = Block::from_name("minecraft:lever").unwrap();
        assert_eq!(
            world.get_block_raw(BlockPos::new(20, 32, 20)),
            lever.get_id()
        );
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn schematic_world_shifts_negative_offset_to_origin() {
        let path = write_test_schematic("neg", BlockPos::new(-4, 8, -4));
        let (world, bounds) = crate::schematic_world(&path).unwrap();
        assert_eq!(bounds, (BlockPos::new(0, 8, 0), BlockPos::new(0, 8, 0)));
        let lever = Block::from_name("minecraft:lever").unwrap();
        assert_eq!(world.get_block_raw(BlockPos::new(0, 8, 0)), lever.get_id());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn circuit_name_is_sanitized() {
        assert_eq!(
            circuit_name_for(Path::new("/tmp/OctalPus1_11_19_2025.schem")),
            "OctalPus1_11_19_2025"
        );
        assert_eq!(circuit_name_for(Path::new("my build.schem.gz")), "my_build");
        assert_eq!(circuit_name_for(Path::new("!!!.schem")), "circuit");
    }
}
