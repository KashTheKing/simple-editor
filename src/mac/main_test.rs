//! Tests only: AppKit wants the main thread, and libtest runs every test on another one. `child(name, ..)` starts
//! this test binary again with `SE_MAIN_TEST=<name>`; there a static constructor runs the function of that name
//! on the main thread and ends the process before libtest starts.

use objc2::MainThreadMarker;

/// The functions that can run there.
const ALL: &[(&str, fn(MainThreadMarker))] = &[
    ("helper-window", crate::engine::wgc::tests::helper_window),
    ("pill", crate::engine::rec_pill::panel::tests::pill),
    ("pill-shown", crate::engine::rec_pill::panel::tests::pill_shown),
    ("reopen", |_| crate::mac::access::tests::reopen()),
];

#[used]
#[link_section = "__DATA,__mod_init_func"]
static START: extern "C" fn() = start;

extern "C" fn start() {
    let Ok(name) = std::env::var("SE_MAIN_TEST") else { return };
    let ok = std::panic::catch_unwind(|| match (ALL.iter().find(|(n, _)| *n == name), MainThreadMarker::new()) {
        (Some((_, f)), Some(mtm)) => objc2::rc::autoreleasepool(|_| f(mtm)),
        _ => panic!("no main-thread test {name}"),
    });
    std::process::exit(if ok.is_ok() { 0 } else { 101 });
}

/// This binary again, running `name` on its main thread.
pub fn child(name: &str) -> std::process::Command {
    let mut c = std::process::Command::new(std::env::current_exe().unwrap());
    c.env("SE_MAIN_TEST", name);
    c
}
