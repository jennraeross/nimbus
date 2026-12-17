//! The isolated preview helper binary. The app starts one process per preview request
//! inside an OS sandbox and kills it after 3 seconds (8 seconds for PDF pages). A PDF
//! document reuses one process for all of its pages.

use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let result = nimbus_preview::serve(stdin.lock(), stdout.lock());
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let _ = writeln!(std::io::stderr(), "nimbus-preview: {err}");
            ExitCode::FAILURE
        }
    }
}
