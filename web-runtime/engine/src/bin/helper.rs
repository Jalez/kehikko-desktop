//! Every Chromium child process of the runtime (renderer, GPU, utility, plugin, alerts) runs this, as one of the five
//! `Kehikot Web Helper*.app` beside the framework. It finds the framework three folders up, which holds both inside
//! an app's `Contents/Frameworks` and in a runtime folder of its own.
use cef::{args::Args, *};

fn main() {
    let args = Args::new();

    #[cfg(target_os = "macos")]
    let _sandbox = {
        let mut sandbox = cef::sandbox::Sandbox::new();
        sandbox.initialize(args.as_main_args());
        sandbox
    };

    #[cfg(target_os = "macos")]
    let _loader = {
        let loader = library_loader::LibraryLoader::new(&std::env::current_exe().unwrap(), true);
        assert!(loader.load(), "the helper could not load the framework three folders up");
        loader
    };

    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    std::process::exit(execute_process(Some(args.as_main_args()), None::<&mut App>, std::ptr::null_mut()));
}
