use std::{env, path::PathBuf, process::Command};

fn main() {
    bundle_cli();
    tauri_build::build()
}

// Build the standalone CLI for the *app's* target, including cross-built Mac releases.
// Keep its Cargo workspace and output separate so the two builds never share a lock.
fn bundle_cli() {
    let cli = PathBuf::from("../crates/instaade");
    for input in ["Cargo.toml", "Cargo.lock", "src"] {
        println!("cargo:rerun-if-changed={}", cli.join(input).display());
    }
    let target = env::var("TARGET").unwrap();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("cli");
    let status = Command::new(env::var_os("CARGO").unwrap())
        .current_dir(cli)
        .args([
            "build",
            "--locked",
            "--release",
            "--target",
            &target,
            "--target-dir",
        ])
        .arg(&out)
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .status()
        .expect("start the instaade CLI build");
    assert!(status.success(), "could not build the instaade CLI");
    let name = if env::var("CARGO_CFG_TARGET_OS").unwrap() == "windows" {
        "instaade.exe"
    } else {
        "instaade"
    };
    let binary = out.join(target).join("release").join(name);
    println!("cargo:rustc-env=INSTAADE_BUNDLED_CLI={}", binary.display());
}
