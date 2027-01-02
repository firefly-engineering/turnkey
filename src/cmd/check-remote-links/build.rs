use std::process::Command;

// Runs the C compiler buck2 gives a build script, from a directory of the
// script's choosing, as the cc crate does
fn main() {
    let out_dir = std::env::var("OUT_DIR").unwrap();
    for tool in ["CC", "CXX", "AR"] {
        let path = std::fs::canonicalize(std::env::var(tool).unwrap()).unwrap();
        let status = Command::new(&path)
            .arg("--version")
            .current_dir(&out_dir)
            .status()
            .unwrap_or_else(|error| panic!("{tool}, {}: {error}", path.display()));
        assert!(status.success(), "{tool} failed: {status}");
    }
}
