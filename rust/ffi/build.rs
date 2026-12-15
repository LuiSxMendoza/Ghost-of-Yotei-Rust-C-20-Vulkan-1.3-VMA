use std::env;
use std::path::PathBuf;

fn main() {
    // Re-ejecuta si cambian las fuentes Rust que definen la interfaz FFI.
    println!("cargo:rerun-if-changed=src/lib.rs");
    println!("cargo:rerun-if-changed=cbindgen.toml");
    println!("cargo:rerun-if-changed=../loader/src/lib.rs");
    println!("cargo:rerun-if-changed=../loader/src/memory_map.rs");
    println!("cargo:rerun-if-changed=../hle/src/lib.rs");
    println!("cargo:rerun-if-changed=../hle/src/dispatcher.rs");
    println!("cargo:rerun-if-changed=../shader-lifter/src/lib.rs");

    let crate_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let workspace_root = crate_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root");
    let out_header = workspace_root.join("cpp").join("include").join("yotei_core.h");

    if let Some(parent) = out_header.parent() {
        std::fs::create_dir_all(parent).expect("crear cpp/include");
    }

    let config = cbindgen::Config::from_file(crate_dir.join("cbindgen.toml"))
        .expect("leer cbindgen.toml");

    match cbindgen::Builder::new()
        .with_crate(&crate_dir)
        .with_config(config)
        .generate()
    {
        Ok(bindings) => {
            bindings.write_to_file(&out_header);
        }
        Err(err) => {
            // No abortar el build de Rust por un fallo de cbindgen, pero avisar.
            println!("cargo:warning=cbindgen no pudo generar yotei_core.h: {err}");
        }
    }
}
