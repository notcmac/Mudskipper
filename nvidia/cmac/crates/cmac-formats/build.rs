//! Says what to do when the BCPack tables are not there: git ignores this copy, and the compiler's
//! own message names only the missing file. (Not in `bcpack.rs`, whose bytes are part of the key of
//! the decoded results a player keeps.)

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/bcpack-tables.bin");
    if !std::path::Path::new("src/bcpack-tables.bin").is_file() {
        panic!(
            "nvidia/cmac/crates/cmac-formats/src/bcpack-tables.bin is missing. From the repository's top folder run: \
             Copy-Item apps\\mudskipper\\bin\\bcpack-tables.bin nvidia\\cmac\\crates\\cmac-formats\\src\\"
        );
    }
}
