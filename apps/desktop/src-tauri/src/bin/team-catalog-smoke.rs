#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#[path = "../native_origin.rs"]
mod native_origin;
#[path = "../rehearsal_custody.rs"]
mod rehearsal_custody;
#[path = "../team_catalog.rs"]
mod team_catalog;
#[path = "../team_catalog_rehearsal.rs"]
mod team_catalog_rehearsal;
#[path = "../team_catalog_webview_fixture.rs"]
mod team_catalog_webview_fixture;
#[path = "../team_catalog_webview_smoke.rs"]
mod team_catalog_webview_smoke;

fn rehearse() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 1 || args[0] != team_catalog_webview_smoke::ARG {
        return Err(std::io::Error::other("private team smoke flag required").into());
    }
    let scratch = rehearsal_custody::Scratch::new()?;
    team_catalog_webview_smoke::rehearse(scratch.root())?;
    scratch.finish(
        team_catalog_webview_smoke::stage,
        team_catalog_webview_smoke::fail,
    )?;
    println!("{}", team_catalog_webview_smoke::MARKER);
    Ok(())
}
fn main() {
    if rehearse().is_err() {
        team_catalog_webview_smoke::fail(33);
        std::process::exit(2);
    }
}
