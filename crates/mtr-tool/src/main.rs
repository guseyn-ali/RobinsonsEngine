mod ai;
mod anim;
mod camera;
mod campath;
mod driven;
mod commands;
mod common;
mod cut;
mod dbl;
mod font;
mod hog;
mod lang;
mod light;
mod mat;
mod mesh;
mod navmesh;
mod particle;
mod props;
mod render;
mod skel;
mod sound;
mod sx;
mod tables;
mod tex;
mod varlib;
mod visibility;
mod vm;
mod world;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "mtr", about = "Inspect Meet the Robinsons game data")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Work with .hog archives
    Hog {
        #[command(subcommand)]
        cmd: HogCmd,
    },
    /// Inspect enemy AI scripts, parameters, and weapons
    Ai {
        #[command(subcommand)]
        cmd: AiCmd,
    },
    /// Work with 0x0284 navmesh chunks
    Navmesh {
        #[command(subcommand)]
        cmd: NavmeshCmd,
    },
    /// Work with .dbl chunk bundles
    Dbl {
        #[command(subcommand)]
        cmd: DblCmd,
    },
    /// Work with textures (dbl chunk 0x82)
    Tex {
        #[command(subcommand)]
        cmd: TexCmd,
    },
    /// Work with meshes (dbl chunks 0x22 static, 0x23 skinned)
    Mesh {
        #[command(subcommand)]
        cmd: MeshCmd,
    },
    /// Work with materials (dbl chunks 0x67, 0x29)
    Mat {
        #[command(subcommand)]
        cmd: MatCmd,
    },
    /// Work with skeletons (bone records after the models in dbl chunk 0x23)
    Skel {
        #[command(subcommand)]
        cmd: SkelCmd,
    },
    /// Work with animations (.mdb files, chunks 0x100 and 0x102)
    Anim {
        #[command(subcommand)]
        cmd: AnimCmd,
    },
    /// Work with level layout (scene nodes, dbl chunk 0x60)
    World {
        #[command(subcommand)]
        cmd: WorldCmd,
    },
    /// Work with bitmap fonts (data_dx/fonts/*.fnt + atlas .DBL)
    Font {
        #[command(subcommand)]
        cmd: font::FontCmd,
    },
    /// Work with localisation dictionaries (data/lang/*.dct, *.chars)
    Lang {
        #[command(subcommand)]
        cmd: lang::LangCmd,
    },
    /// Work with cutscenes (.cut: timeline, curves, animation)
    Cut {
        #[command(subcommand)]
        cmd: cut::CutCmd,
    },
    /// Work with lights (0x200) and locators (0x201)
    Light {
        #[command(subcommand)]
        cmd: light::LightCmd,
    },
    /// Work with per-model properties (dbl chunk 0x209)
    Props {
        #[command(subcommand)]
        cmd: props::PropsCmd,
    },
    /// Work with compiled .sx scripts (SLNG)
    Sx {
        #[command(subcommand)]
        cmd: sx::SxCmd,
    },
    /// Work with .dba sound banks (DOMS)
    Sound {
        #[command(subcommand)]
        cmd: sound::SoundCmd,
    },
    /// Work with camera and actor paths (0x203 polylines, 0x210 splines)
    Campath {
        #[command(subcommand)]
        cmd: campath::CampathCmd,
    },
    /// Driven-key animation (0x98 nodes, 0x99 curves, 0x9A drivers): falling floors, pillars
    Driven {
        #[command(subcommand)]
        cmd: driven::DrivenCmd,
    },
    /// Visibility regions (0x69) and the scene nodes in each (0x68)
    Vis {
        #[command(subcommand)]
        cmd: visibility::VisCmd,
    },
    /// Survey camera volumes, actors, paths, and natives
    Camera {
        #[command(subcommand)]
        cmd: camera::CameraCmd,
    },
    /// Run .sx scripts in the headless VM
    Vm {
        #[command(subcommand)]
        cmd: vm::VmCmd,
    },
    /// Work with particle systems (data_dx/particles/*.dbl)
    Particle {
        #[command(subcommand)]
        cmd: particle::ParticleCmd,
    },
    /// Work with game data tables (.sca, .col, .mission, .tbl, .tbd)
    Tables {
        #[command(subcommand)]
        cmd: tables::TablesCmd,
    },
    /// Work with VLIB compiled .var libraries (weapons.lib)
    Varlib {
        #[command(subcommand)]
        cmd: varlib::VarlibCmd,
    },
}

#[derive(Subcommand)]
pub(crate) enum WorldCmd {
    /// List a level's scene nodes with the model each one places
    List { file: PathBuf },
    /// Check every level's nodes against its models
    Scan { dir: PathBuf },
    /// List placed objects, their .sx scripts, and ai/ parameters from <level>.AP
    Scripts { file: PathBuf },
}

#[derive(Subcommand)]
pub(crate) enum AnimCmd {
    /// List the animations and action names in an .mdb
    List { file: PathBuf },
    /// Parse every .mdb under a directory and report problems
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
pub(crate) enum SkelCmd {
    /// Print a file's bone tree with bind-pose positions
    List { file: PathBuf },
    /// Parse every skeleton under a directory and report problems
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
pub(crate) enum MatCmd {
    /// List materials in a .dbl with the textures they use
    List { file: PathBuf },
    /// Cross-check materials against textures and meshes in every .dbl under a directory
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
pub(crate) enum MeshCmd {
    /// List the models in a .dbl
    List { file: PathBuf },
    /// Export models to one Wavefront OBJ (each part as its own group)
    Obj {
        file: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        /// Export only models whose name contains this text
        #[arg(long)]
        filter: Option<String>,
        /// Include every part, not just part 0 (extra parts look like LODs)
        #[arg(long)]
        all_parts: bool,
    },
    /// Render models to a shaded PNG (orthographic, software rasteriser)
    Png {
        file: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        /// Render only models whose name contains this text
        #[arg(long)]
        filter: Option<String>,
        /// Include every part, not just part 0 (extra parts look like LODs)
        #[arg(long)]
        all_parts: bool,
        /// Camera: iso, top, front, side
        #[arg(long, default_value = "iso")]
        view: String,
        #[arg(long, default_value_t = 768)]
        size: u32,
        /// Ignore materials and draw flat grey
        #[arg(long)]
        flat: bool,
        /// Frame to show for animated textures
        #[arg(long, default_value_t = 0)]
        frame: usize,
        /// Draw the skeleton (bind pose) on top
        #[arg(long)]
        bones: bool,
        /// Pose the model with an animation from this .mdb (skins the mesh; add --bones for the skeleton)
        #[arg(long)]
        anim: Option<PathBuf>,
        /// Animation name (case-insensitive substring) for --anim
        #[arg(long, default_value = "")]
        clip: String,
        /// Key time to sample for --anim
        #[arg(long, default_value_t = 0.0)]
        time: f32,
        /// With --anim, render the whole clip as an animated PNG
        #[arg(long)]
        animate: bool,
        /// Playback rate for --animate (frames per second)
        #[arg(long, default_value_t = 30)]
        fps: u16,
    },
    /// Parse every mesh chunk under a directory and report problems
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
pub(crate) enum TexCmd {
    /// List textures in a .dbl
    List { file: PathBuf },
    /// Decode textures in a .dbl to PNG files
    Export {
        file: PathBuf,
        #[arg(short, long, default_value = "extracted")]
        out: PathBuf,
    },
    /// Check every texture under a directory: formats, sizes, bounds
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
pub(crate) enum DblCmd {
    /// List the chunks in a bundle
    List { file: PathBuf },
    /// Write each chunk's data to <out>/<index>_<kind>.bin
    Extract {
        file: PathBuf,
        #[arg(short, long, default_value = "extracted")]
        out: PathBuf,
    },
    /// Parse every .dbl under a directory and summarise chunk types
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
pub(crate) enum NavmeshCmd {
    /// List 0x0284 navmesh chunks in a .dbl
    List { file: PathBuf },
    /// Parse every 0x0284 navmesh chunk under a directory
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
pub(crate) enum AiCmd {
    /// Survey enemy AI scripts, .AP parameters, and weapons.lib records
    Survey {
        dir: PathBuf,
        #[arg(long)]
        script: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum HogCmd {
    /// List the files in an archive
    List { archive: PathBuf },
    /// Extract every file (or only the named ones) into a directory
    Extract {
        archive: PathBuf,
        #[arg(short, long, default_value = "extracted")]
        out: PathBuf,
        /// Only extract these entry names (case-insensitive)
        names: Vec<String>,
    },
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Hog { cmd } => hog::run(cmd),
        Cmd::Dbl { cmd } => dbl::run(cmd),
        Cmd::Tex { cmd } => tex::run(cmd),
        Cmd::Mesh { cmd } => mesh::run(cmd),
        Cmd::Mat { cmd } => mat::run(cmd),
        Cmd::Skel { cmd } => skel::run(cmd),
        Cmd::Anim { cmd } => anim::run(cmd),
        Cmd::World { cmd } => world::run(cmd),
        Cmd::Cut { cmd } => cut::run(cmd),
        Cmd::Light { cmd } => light::run(cmd),
        Cmd::Lang { cmd } => lang::run(cmd),
        Cmd::Font { cmd } => font::run(cmd),
        Cmd::Props { cmd } => props::run(cmd),
        Cmd::Sx { cmd } => sx::run(cmd),
        Cmd::Sound { cmd } => sound::run(cmd),
        Cmd::Campath { cmd } => campath::run(cmd),
        Cmd::Driven { cmd } => driven::run(cmd),
        Cmd::Vis { cmd } => visibility::run(cmd),
        Cmd::Camera { cmd } => camera::run(cmd),
        Cmd::Vm { cmd } => vm::run(cmd),
        Cmd::Particle { cmd } => particle::run(cmd),
        Cmd::Tables { cmd } => tables::run(cmd),
        Cmd::Varlib { cmd } => varlib::run(cmd),
        Cmd::Ai { cmd } => ai::run(cmd),
        Cmd::Navmesh { cmd } => navmesh::run(cmd),
    }
}
