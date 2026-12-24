//! The server as a program that a client starts. Messages come through standard input and leave
//! through standard output, one in each line. Logs go to standard error.

#[cfg(not(target_arch = "wasm32"))]
mod stdio;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    stdio::main()
}

/// In wasm there is only the library.
#[cfg(target_arch = "wasm32")]
fn main() {}
