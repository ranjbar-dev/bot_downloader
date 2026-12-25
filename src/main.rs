use std::process::ExitCode;

fn main() -> ExitCode {
    match igsave::cli::main(std::env::args_os().skip(1)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("igsave: {error:#}");
            ExitCode::FAILURE
        }
    }
}
