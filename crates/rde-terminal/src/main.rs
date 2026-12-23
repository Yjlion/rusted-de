//! Terminal emulator: alacritty's emulation, drawn with one picture per row so
//! that only rows that changed are painted again.

mod font;
mod input;
mod paint;
mod tab;
mod window;

const USAGE: &str = "\
Usage: rde-terminal [--working-directory DIR] [-e COMMAND [ARGUMENT]...]";

#[derive(Debug, Default, PartialEq)]
pub struct Options {
    pub directory: Option<std::path::PathBuf>,
    pub command: Vec<String>,
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-e" | "--" => {
                options.command = args.by_ref().collect();
                if options.command.is_empty() {
                    return Err(format!("{arg} needs a command\n{USAGE}"));
                }
            }
            "--working-directory" => {
                let dir = args.next().ok_or("--working-directory needs a directory")?;
                options.directory = Some(dir.into());
            }
            _ => return Err(USAGE.into()),
        }
    }
    Ok(options)
}

fn main() {
    rde_common::desktop::hide_session_bus();
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("rde-terminal {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let options = parse(std::env::args().skip(1)).unwrap_or_else(|message| {
        eprintln!("{message}");
        std::process::exit(2);
    });
    if let Err(error) = window::run(options) {
        rde_common::log!("{error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        let parse = |args: &[&str]| parse(args.iter().map(|s| s.to_string()));
        let options = parse(&["--working-directory", "/tmp", "-e", "vi", "-e"]).unwrap();
        assert_eq!(options.directory, Some("/tmp".into()));
        assert_eq!(options.command, ["vi", "-e"]);
        assert!(parse(&["-e"]).is_err());
        assert!(parse(&["what"]).is_err());
    }
}
