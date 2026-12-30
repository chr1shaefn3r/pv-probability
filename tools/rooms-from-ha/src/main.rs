//! Write the heating tools' rooms file from Home Assistant's floors, areas, thermometers
//! and floor areas.

use std::io::Write as _;

use anyhow::Result;
use clap::Parser;

use ha_recorder::source::open_database;

use rooms_from_ha::cli::Args;
use rooms_from_ha::file::{self, Written};
use rooms_from_ha::recorded::Recorded;
use rooms_from_ha::registry::Registries;
use rooms_from_ha::select;

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error}");
        for cause in error.chain().skip(1) {
            eprintln!("  caused by: {cause}");
        }
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args = Args::parse();
    let choices = args.choices()?;
    let registries = Registries::read(&args.storage)?;
    let recorded = args
        .db
        .as_deref()
        .map(|db| Recorded::read(&open_database(db)?))
        .transpose()?;
    let rooms = select::rooms(&registries, &choices, recorded.as_ref())?;

    let command = file::command_line(
        std::env::args_os()
            .skip(1)
            .map(|word| word.to_string_lossy().into_owned()),
    );
    let text = file::contents(&rooms, &command);
    let summary = file::summary(&rooms, args.verbose > 0);
    let counts = file::counts(&rooms);
    if args.to_stdout() {
        // The file is the output; what the run says goes beside it.
        std::io::stdout().write_all(text.as_bytes())?;
        eprint!("{summary}");
        eprintln!("{counts}");
        return Ok(());
    }
    let written = file::write(&args.out, &text, args.force)?;
    print!("{summary}");
    println!(
        "{} {}: {counts}",
        match written {
            Written::Created => "wrote",
            Written::Replaced => "rewrote",
            Written::Unchanged => "unchanged",
        },
        args.out.display()
    );
    Ok(())
}
