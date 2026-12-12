use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=assets/runeshot.rc");
    println!("cargo:rerun-if-changed=assets/runeshot.ico");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    let major = env!("CARGO_PKG_VERSION_MAJOR");
    let minor = env!("CARGO_PKG_VERSION_MINOR");
    let patch = env!("CARGO_PKG_VERSION_PATCH");
    let version = env!("CARGO_PKG_VERSION");
    std::fs::write(
        out.join("reclip-version.h"),
        format!("#define RECLIP_FILE_VERSION {major},{minor},{patch},0\n#define RECLIP_VERSION \"{version}\"\n"),
    )
    .expect("could not write ReClip Windows version metadata");

    embed_resource::compile_for("assets/runeshot.rc", ["reclip"], embed_resource::NONE)
        .manifest_required()
        .expect("could not embed the ReClip Windows resources");
}
