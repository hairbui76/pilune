//! Shows the windows listed in a workspace file again and ends, as the guard does. The test
//! `a_process_that_restored_windows_ends` needs a program whose main thread does this, because a test runs on another one.

fn main() {
    let path = std::env::args_os().nth(1).expect("the path of a workspace file");
    #[cfg(windows)]
    pilune_platform::desks::restore(std::path::Path::new(&path));
}
