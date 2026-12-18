//! Every Chromium child process of the runtime (renderer, GPU, utility, plugin, alerts) runs this, as one of the five
//! `Kehikot Web Helper*.app` beside the framework. It finds the framework three folders up, which holds both inside
//! an app's `Contents/Frameworks` and in a runtime folder of its own.
use cef::{args::Args, *};

fn main() {
    let args = Args::new();

    // Chromium's sandbox lets a helper read only inside the app that started it. A runtime folder outside that app
    // (fetched on first use) is not readable once the sandbox is on, so there the framework is loaded first.
    // Which order works where is what web-runtime.yml's "Where the runtime may live" measures.
    #[cfg(target_os = "macos")]
    let load_first = std::env::var_os("KEHIKOT_WEB_HELPER_LOAD_FIRST").is_some();
    #[cfg(target_os = "macos")]
    let load = || {
        let loader = library_loader::LibraryLoader::new(&std::env::current_exe().unwrap(), true);
        assert!(loader.load(), "the helper could not load the framework three folders up");
        loader
    };
    #[cfg(target_os = "macos")]
    let early = load_first.then(load);
    #[cfg(target_os = "macos")]
    let _sandbox = {
        let mut sandbox = cef::sandbox::Sandbox::new();
        sandbox.initialize(args.as_main_args());
        sandbox
    };
    #[cfg(target_os = "macos")]
    let _loader = early.unwrap_or_else(load);

    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    std::process::exit(execute_process(Some(args.as_main_args()), None::<&mut App>, std::ptr::null_mut()));
}
