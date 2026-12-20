use clap::{Parser, Subcommand};
use line_index::{LineIndex, TextSize};
use mchprs_blocks::BlockPos;
use mchprs_redpiler::{
    passes::{PassPipeline, PassPipelineBuilder, PassRegistry},
    ril::RILModule,
    CompilerOptions,
};
use mchprs_schematic::{load_schematic, paste_clipboard};
use mchprs_world::testing::TestWorld;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod compile;
mod dump;
mod test;

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Test {
        /// Path to the test or test directory
        path: PathBuf,

        #[arg(long)]
        update: bool,
    },
    Compile {
        /// Path to the input file
        input_path: PathBuf,

        /// Path to the output file
        #[arg(short = 'o')]
        output_path: Option<PathBuf>,

        /// Enable optimization passes which may significantly increase compile times.
        #[arg(long, short = 'O')]
        optimize: bool,
        /// Only flush lamp, button, lever, pressure plate, or trapdoor updates.
        #[arg(long, short)]
        io_only: bool,
        /// Consider a redstone dot to be an output block (for color screens)
        #[arg(long, short = 'd')]
        wire_dot_out: bool,
        /// Consider "illegal" redstone wires to be an output block (for sprite screens)
        #[arg(long, short = 'l')]
        illegal_states_out: bool,
        /// Consider a redstone cross to be an output block (for sprite screens without illegal wire states)
        #[arg(long, short = 'c')]
        wire_cross_out: bool,
        /// Print out the RIL circuit after every redpiler pass
        #[arg(long)]
        print_after_all: bool,
        /// A comma separated list of passes to run. This can only be used by the rilc driver.
        #[arg(long)]
        passes: Option<String>,
    },
    Dump {
        /// Path to the schematic file (.schem or .schem.gz)
        schematic_path: PathBuf,

        /// Path to the output file. Prints to stdout if not specified.
        #[arg(short = 'o')]
        output_path: Option<PathBuf>,

        /// Name of the dumped circuit. Defaults to the schematic file name.
        #[arg(long)]
        name: Option<String>,

        /// Enable optimization passes which may significantly increase compile times.
        #[arg(long, short = 'O')]
        optimize: bool,
        /// Only flush lamp, button, lever, pressure plate, or trapdoor updates.
        #[arg(long, short)]
        io_only: bool,
        /// Consider a redstone dot to be an output block (for color screens)
        #[arg(long, short = 'd')]
        wire_dot_out: bool,
        /// Consider "illegal" redstone wires to be an output block (for sprite screens)
        #[arg(long, short = 'l')]
        illegal_states_out: bool,
        /// Consider a redstone cross to be an output block (for sprite screens without illegal wire states)
        #[arg(long, short = 'c')]
        wire_cross_out: bool,
        /// Print out the RIL circuit after every redpiler pass
        #[arg(long)]
        print_after_all: bool,
        /// A comma separated list of passes to run. This can only be used by the rilc driver.
        #[arg(long)]
        passes: Option<String>,
    },
    Version,
}

fn load_world(
    ril_file_path: &Path,
    schem_path: &Option<String>,
) -> Option<(TestWorld, (BlockPos, BlockPos))> {
    let Some(schem_path) = schem_path else {
        return Some((
            TestWorld::new(1, 1, 1),
            (BlockPos::zero(), BlockPos::zero()),
        ));
    };
    schematic_world(&ril_file_path.parent().unwrap().join(schem_path))
}

/// Loads a Sponge schematic into a [`TestWorld`] which redpiler passes can run on.
///
/// `load_schematic` stores the negated file `Offset` in the clipboard, so pasting at the
/// origin restores the schematic's original world coordinates and RIL `Loc` comments match
/// the world the schematic was taken from. A negative file offset would place blocks outside
/// of the 0-based chunk grid of `TestWorld`, which silently drops them, so such schematics
/// are shifted to the origin instead.
pub fn schematic_world(schem_path: &Path) -> Option<(TestWorld, (BlockPos, BlockPos))> {
    let Ok(schematic) = load_schematic(schem_path) else {
        eprintln!("error: failed to load schematic at path: {:?}", schem_path);
        return None;
    };

    // Pasting at `paste` places the first block of the schematic at `paste - clipboard.offset`.
    // The clipboard offset is the negated file offset, so pasting at the origin restores the
    // original world coordinates. For a negative file offset, shift the paste position so the
    // blocks land at the origin instead of being dropped outside of the world.
    let paste = BlockPos::new(
        schematic.offset_x.max(0),
        schematic.offset_y.max(0),
        schematic.offset_z.max(0),
    );
    let first_pos =
        paste - BlockPos::new(schematic.offset_x, schematic.offset_y, schematic.offset_z);
    let end_pos = BlockPos::new(
        first_pos.x + schematic.size_x as i32 - 1,
        first_pos.y + schematic.size_y as i32 - 1,
        first_pos.z + schematic.size_z as i32 - 1,
    );

    let x_size = ((end_pos.x + 1).max(0) as usize).div_ceil(16) as i32;
    let y_size = ((end_pos.y + 1).max(0) as usize).div_ceil(16) as i32;
    let z_size = ((end_pos.z + 1).max(0) as usize).div_ceil(16) as i32;
    let mut world = TestWorld::new(x_size, y_size, z_size);
    paste_clipboard(&mut world, &schematic, paste, true);

    Some((world, (first_pos, end_pos)))
}

fn load_ril(path: &Path, src: &str) -> Option<RILModule> {
    match RILModule::parse_from_string(src) {
        Ok(module) => Some(module),
        Err(err) => {
            eprintln!("error: failed to load RIL module at path: {:?}", &path);
            let file_name = path.file_name().unwrap();
            let line_index = LineIndex::new(src);
            let pos = TextSize::new(err.pos as u32);
            let line_col = line_index.line_col(pos);
            eprintln!(
                "{}:{}:{} {}",
                file_name.display(),
                line_col.line + 1,
                line_col.col + 1,
                err.message
            );
            None
        }
    }
}

fn parse_pass_pipeline<'p>(
    registry: &'p PassRegistry<TestWorld>,
    passes: &str,
) -> Option<PassPipeline<'p, TestWorld>> {
    let mut builder = PassPipelineBuilder::new(registry);
    for driver_key in passes.split(',') {
        if !builder.add_pass_by_driver_key(driver_key) {
            eprintln!("error: failed to add pass with key: {}", driver_key);
            return None;
        }
    }
    Some(builder.build())
}

pub fn get_version_string() -> String {
    format!(
        "{} v{}\n{}",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION"),
        env!("GIT_HASH")
    )
}

fn main() -> ExitCode {
    tracing_subscriber::fmt::init();

    let cli = Cli::parse();

    match cli.command {
        Command::Test { path, update } => {
            return if test::run_tests(path, update) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
        Command::Compile {
            input_path,
            output_path,
            optimize,
            io_only,
            wire_dot_out,
            illegal_states_out,
            wire_cross_out,
            print_after_all,
            passes,
        } => {
            let options = CompilerOptions {
                optimize,
                io_only,
                update: false,
                export_dot_graph: false,
                wire_dot_out,
                illegal_states_out,
                wire_cross_out,
                print_after_all,
                print_before_backend: false,
                backend_variant: Default::default(),
                passes,
            };
            compile::compile(&input_path, &output_path, &options);
        }
        Command::Dump {
            schematic_path,
            output_path,
            name,
            optimize,
            io_only,
            wire_dot_out,
            illegal_states_out,
            wire_cross_out,
            print_after_all,
            passes,
        } => {
            let options = CompilerOptions {
                optimize,
                io_only,
                update: false,
                export_dot_graph: false,
                wire_dot_out,
                illegal_states_out,
                wire_cross_out,
                print_after_all,
                print_before_backend: false,
                backend_variant: Default::default(),
                passes,
            };
            let circuit_name = name.unwrap_or_else(|| dump::circuit_name_for(&schematic_path));
            dump::dump(&schematic_path, &output_path, &circuit_name, &options);
        }
        Command::Version => {
            println!("{}", get_version_string());
        }
    }
    ExitCode::SUCCESS
}
