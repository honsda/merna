use super::*;

#[derive(Parser, Debug)]
#[command(
    name = "merna",
    version = VERSION,
    about = "Streaming map -> Minecraft Java (Anvil) exporter",
    long_about = "merna turns four per-block raster maps (height, water, materials, biomes) plus a small \
                  scene descriptor into a playable Minecraft Java Edition world (level.dat + region/*.mca).\n\n\
                  Run `merna` with no arguments to print this command list; `merna gui` opens the desktop \
                  world editor. `merna --maps DIR --out DIR` is shorthand for `merna export --maps DIR --out DIR`.",
    propagate_version = true,
    arg_required_else_help = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    Export(ExportArgs),
    Build(BuildArgs),
    Verify(VerifyArgs),
    Bench(BenchArgs),
    Info(InfoArgs),
    Datapack(DatapackArgs),
    Schem(SchemArgs),
    Serve(ServeArgs),
    Script(ScriptArgs),
    Gui(GuiArgs),
    Install(install::InstallArgs),
    Uninstall(install::UninstallArgs),
    Completions(CompletionsArgs),
}

#[derive(Args, Debug)]
pub struct ExportArgs {
    #[arg(short, long, value_name = "DIR")]
    pub maps: PathBuf,

    #[arg(short, long, value_name = "DIR")]
    pub out: PathBuf,

    #[arg(short = 'j', long, value_name = "N")]
    pub threads: Option<usize>,

    #[arg(short, long, value_name = "1..12", default_value_t = 6,
          value_parser = clap::value_parser!(i32).range(1..=12))]
    pub compression: i32,

    #[arg(long, value_name = "X,Z", value_parser = parse_pair)]
    pub region: Vec<(i32, i32)>,

    #[arg(long, value_name = "X1,Z1,X2,Z2", value_parser = parse_quad, conflicts_with = "region")]
    pub range: Option<((i32, i32), (i32, i32))>,

    #[arg(short, long)]
    pub force: bool,

    #[arg(long, value_name = "N", allow_negative_numbers = true)]
    pub seed: Option<i64>,

    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,

    #[arg(long, value_name = "X,Z", value_parser = parse_pair)]
    pub spawn: Option<(i32, i32)>,

    #[arg(long, value_name = "FILE")]
    pub level_template: Option<PathBuf>,

    #[arg(long = "mc-version", visible_alias = "mcv", value_name = "VERSION")]
    pub mc_version: Option<String>,

    #[arg(long, value_name = "KIND[:PERCENT]")]
    pub trees: Option<String>,

    #[arg(long)]
    pub no_level: bool,

    #[arg(long, value_name = "UNIX_SECS", allow_negative_numbers = true)]
    pub mtime: Option<i64>,

    #[arg(long)]
    pub verify: bool,

    #[arg(long, value_name = "DIR")]
    pub reference: Option<PathBuf>,

    #[arg(long)]
    pub dry_run: bool,

    #[arg(long)]
    pub json: bool,

    #[arg(short, long)]
    pub quiet: bool,
}

impl ExportArgs {
    pub fn options(&self) -> ExportOptions {
        let mut o = ExportOptions::new(&self.maps, &self.out);
        o.threads = self.threads;
        o.compression = self.compression;
        o.force = self.force;
        o.regions = self.region.clone();
        o.region_range = self.range;
        o.seed = self.seed;
        o.level_name = self.name.clone();
        o.spawn = self.spawn.map(|(x, z)| (x, 0, z));
        o.level_template = self.level_template.clone();
        o.mc_version = self.mc_version.clone();
        o.trees = self.trees.clone();
        o.no_level = self.no_level;
        o.mtime = self.mtime;
        o
    }
}

#[derive(Args, Debug)]
pub struct BuildArgs {
    #[arg(value_name = "SCENE")]
    pub scene: PathBuf,

    #[arg(short, long, value_name = "DIR")]
    pub out: Option<PathBuf>,

    #[arg(short, long)]
    pub force: bool,

    #[arg(short, long, value_name = "DIR")]
    pub world: Option<PathBuf>,

    #[arg(long)]
    pub verify: bool,

    #[arg(long = "mc-version", visible_alias = "mcv", value_name = "VERSION")]
    pub mc_version: Option<String>,

    #[arg(long, value_name = "KIND[:PERCENT]")]
    pub trees: Option<String>,

    #[arg(short, long)]
    pub quiet: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct VerifyArgs {
    #[arg(short, long, value_name = "DIR")]
    pub maps: PathBuf,

    #[arg(short, long, value_name = "DIR")]
    pub world: PathBuf,

    #[arg(long, value_name = "DIR")]
    pub reference: Option<PathBuf>,

    #[arg(short, long)]
    pub seed: Option<i64>,

    #[arg(long)]
    pub json: bool,

    #[arg(short, long)]
    pub quiet: bool,
}

#[derive(Args, Debug)]
pub struct BenchArgs {
    #[arg(short, long, value_name = "DIR")]
    pub maps: PathBuf,

    #[arg(short = 'j', long, value_name = "N")]
    pub threads: Option<usize>,

    #[arg(long, value_name = "L1,L2,...", value_delimiter = ',')]
    pub levels: Option<Vec<i32>>,

    #[arg(short, long, value_name = "1..12", conflicts_with = "levels")]
    pub compression: Option<i32>,

    #[arg(long)]
    pub verify: bool,

    #[arg(long, value_name = "DIR")]
    pub reference: Option<PathBuf>,

    #[arg(long)]
    pub keep: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct InfoArgs {
    #[arg(short, long, value_name = "DIR")]
    pub maps: PathBuf,

    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct DatapackArgs {
    #[arg(short, long, value_name = "DIR")]
    pub maps: PathBuf,

    #[arg(short, long, value_name = "DIR")]
    pub out: PathBuf,

    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct SchemArgs {
    #[arg(value_name = "FILE")]
    pub file: PathBuf,

    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct ServeArgs {
    #[arg(long, value_name = "HOST:PORT", default_value = "127.0.0.1:7878")]
    pub addr: String,
}

#[derive(Args, Debug, Default)]
pub struct GuiArgs {
    #[arg(short, long, value_name = "DIR")]
    pub maps: Option<PathBuf>,

    #[arg(short, long, value_name = "DIR")]
    pub out: Option<PathBuf>,

    #[arg(long, value_name = "DIR")]
    pub reference: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub struct ScriptArgs {
    #[command(subcommand)]
    pub cmd: ScriptCmd,
}

#[derive(Subcommand, Debug)]
pub enum ScriptCmd {
    Run {
        file: PathBuf,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        json: bool,
    },
    Check {
        file: PathBuf,
    },
    Show {
        file: PathBuf,
    },
    Emit {
        file: PathBuf,
        #[arg(long, default_value = "wpscript")]
        target: String,
        #[arg(short, long, value_name = "DIR")]
        out: Option<PathBuf>,
    },
}

#[derive(Args, Debug)]
pub struct CompletionsArgs {
    #[arg(value_enum)]
    pub shell: Shell,
}

pub fn parse_pair(s: &str) -> Result<(i32, i32), String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 2 {
        return Err(format!("expected X,Z but got {s:?}"));
    }
    let a = parts[0]
        .trim()
        .parse::<i32>()
        .map_err(|_| format!("bad number {:?}", parts[0]))?;
    let b = parts[1]
        .trim()
        .parse::<i32>()
        .map_err(|_| format!("bad number {:?}", parts[1]))?;
    Ok((a, b))
}

pub fn parse_quad(s: &str) -> Result<((i32, i32), (i32, i32)), String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 4 {
        return Err(format!("expected X1,Z1,X2,Z2 but got {s:?}"));
    }
    let mut n = [0i32; 4];
    for (i, p) in parts.iter().enumerate() {
        n[i] = p
            .trim()
            .parse::<i32>()
            .map_err(|_| format!("bad number {:?}", p))?;
    }
    Ok(((n[0], n[1]), (n[2], n[3])))
}
