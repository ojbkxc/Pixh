//! CI-only adapter for byte verification. It grants no installation authority.
use pixh_package::verify_candidate_artifact;
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};

fn regular(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    true
}

fn verify() -> Result<(), ()> {
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() != 5 {
        return Err(());
    }
    let record = Path::new(&args[1]);
    let artifact = Path::new(&args[2]);
    let target = args[3].to_str().ok_or(())?;
    let source = args[4].to_str().ok_or(())?;
    // Caller must use its newly created, exclusively owned CI scratch directory.
    // Do not interpret metadata as a path or follow a user-supplied directory.
    if !regular(record) || !regular(artifact) || record.parent() != artifact.parent() {
        return Err(());
    }
    let mut json = Vec::new();
    File::open(record)
        .map_err(|_| ())?
        .take(4097)
        .read_to_end(&mut json)
        .map_err(|_| ())?;
    let file = File::open(artifact).map_err(|_| ())?;
    let checked = verify_candidate_artifact(&json, target, source, file).map_err(|_| ())?;
    if artifact.file_name().and_then(|v| v.to_str()) != Some(checked.asset()) {
        return Err(());
    }
    println!("candidate-artifact-byte-match");
    Ok(())
}

fn main() {
    if verify().is_err() {
        eprintln!("candidate-artifact-verification-failed");
        std::process::exit(1);
    }
}
