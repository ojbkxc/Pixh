#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#[path = "../native_origin.rs"]
mod native_origin;
#[path = "../rehearsal_custody.rs"]
mod rehearsal_custody;
#[path = "../runtime_smoke.rs"]
mod runtime_smoke;
use native_origin::{allowed_main, local_asset_url};

fn rehearse() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 1 || args[0] != runtime_smoke::ARG {
        return Err(std::io::Error::other("private runtime smoke flag required").into());
    }
    let scratch = rehearsal_custody::Scratch::new()?;
    runtime_smoke::rehearse(scratch.root())?;
    scratch.finish(
        |code| eprintln!("PIXH_RUNTIME_SMOKE_STAGE_{code}"),
        |code| eprintln!("PIXH_RUNTIME_SMOKE_FAILURE_{code}"),
    )?;
    println!("{}", runtime_smoke::MARKER);
    Ok(())
}
fn main() {
    if rehearse().is_err() {
        eprintln!("PIXH_RUNTIME_SMOKE_FAILURE_33");
        std::process::exit(2);
    }
}
