use std::{env, fs, path::PathBuf};

fn main() {
    let dir = env::var("PLANE9_USERBIN")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../../target/userbin")
        });
    println!("cargo:rerun-if-env-changed=PLANE9_USERBIN");
    println!("cargo:rerun-if-changed={}", dir.display());

    let mut entries = String::new();
    if let Ok(rd) = fs::read_dir(&dir) {
        let mut files: Vec<_> = rd.flatten().collect();
        files.sort_by_key(|e| e.file_name());
        for e in files {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = e.path().canonicalize().unwrap();
            entries += &format!(
                "    ({name:?}, include_bytes!({:?}) as &[u8]),\n",
                path.display().to_string()
            );
        }
    } else {
        println!("cargo:warning=userbin dir not found, embedding no programs");
    }

    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("programs.rs");
    fs::write(
        out,
        format!("pub static PROGRAMS: &[(&str, &[u8])] = &[\n{entries}];\n"),
    )
    .unwrap();
}
