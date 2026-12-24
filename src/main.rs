//! Utility to trim Nintendo DS(i) ROMs.

#![warn(clippy::pedantic)]

mod cli;
mod nds;

use clap::Parser;

use cli::Cli;
use nds::Rom;

fn main() {
    let cli = Cli::parse();

    for src in &cli.files {
        let dest = if cli.inplace {
            src.clone()
        } else {
            src.with_extension(&cli.extension)
        };

        let mut rom = match Rom::open(src) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("'{}': {}", src.display(), e);
                continue;
            }
        };

        if !cli.simulate {
            if cli.inplace {
                if let Err(e) = rom.trim() {
                    eprintln!("'{}': {}", src.display(), e);
                    continue;
                }
            } else if let Err(e) = rom.trim_with_name(&dest) {
                eprintln!("'{}': {}", src.display(), e);
                continue;
            }
        }

        let capacity = match rom.capacity() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("'{}': {}", src.display(), e);
                continue;
            }
        };
        let size = match rom.size() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("'{}': {}", src.display(), e);
                continue;
            }
        };
        println!(
            "'{}': size reduced from {} to {}",
            dest.display(),
            capacity,
            size
        );
    }
}
