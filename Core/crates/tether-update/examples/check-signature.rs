//! Says whether a file carries the release key's signature, the way an installed `tether-fleet`
//! checks `SHA256SUMS` before it updates itself. Tools/tether-distribution/sign-release.sh runs
//! it on a new signature before adding it to a release.
//!
//! ```sh
//! cargo run -p tether-update --example check-signature -- SHA256SUMS SHA256SUMS.sig
//! ```

use std::process::ExitCode;

use tether_update::package::signed_by_release_key;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let (Some(file), Some(signature), None) = (args.next(), args.next(), args.next()) else {
        eprintln!("usage: check-signature <file> <file with its signature>");
        return ExitCode::from(64);
    };
    let read = |path: &std::ffi::OsStr| {
        std::fs::read(path).map_err(|e| eprintln!("{}: {e}", path.to_string_lossy()))
    };
    let (Ok(bytes), Ok(signature)) = (read(&file), read(&signature)) else {
        return ExitCode::from(66);
    };
    if signed_by_release_key(&bytes, &signature) {
        println!("The release key signed {}.", file.to_string_lossy());
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "{} does not carry the release key's signature.",
            file.to_string_lossy()
        );
        ExitCode::FAILURE
    }
}
