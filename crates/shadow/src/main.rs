//! No trusted evidence provider, transport or inspection entry point.

use std::process::ExitCode;

fn main() -> ExitCode {
    // Never infer a clean start from missing supervisor state.
    let _ = apsis_shadow::safety::Gate::start(None);
    ExitCode::FAILURE
}
