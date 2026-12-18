//! `kehikot-web-seal <folder> <arch>`: write the runtime's runtime.json, for the CEF this app speaks
//! (`CEF`), after the folder is signed and stapled. Then check it as the app will, and print what the check says.
use kehikot_web_runtime_manifest as manifest;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, arch] = args.as_slice() else {
        eprintln!("usage: kehikot-web-seal <folder> <aarch64|x86_64>");
        return ExitCode::from(2);
    };
    let dir = Path::new(dir);
    match manifest::seal(dir, manifest::CEF, arch) {
        Ok(sealed) => println!("sealed {} files and links for CEF {} on {arch}", sealed.files.len(), manifest::CEF),
        Err(e) => {
            eprintln!("could not seal {}: {e}", dir.display());
            return ExitCode::FAILURE;
        }
    }
    let status = manifest::check(dir, manifest::CEF, arch);
    println!("{}", status.to_json());
    if matches!(status, manifest::Status::Ready { .. }) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
