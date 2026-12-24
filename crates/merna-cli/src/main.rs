fn main() {
    println!(
        "merna {} (merna-core {}) - map -> Minecraft Anvil exporter",
        env!("CARGO_PKG_VERSION"),
        merna_core::VERSION
    );
    println!("Status: skeleton, not implemented yet.");
    println!("Planned usage: merna --maps <dir> --out <world-dir> [--threads N] [--region x,z] [--force] [--verify]");
    println!("See README.md and docs/worldpainter-analysis.md.");
}
