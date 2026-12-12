//! CLI for building and inspecting efbX application archives.
//!
//! The key is read from `--key-base64`, from the environment variable named by
//! `--key-env`, or from `EFBX_AES_KEY` by default. It is never printed.

use std::env;
use std::fs;
use std::path::Path;

use openefb_appbin::{decode_key_base64, inspect, pack_dir, unpack};

const DEFAULT_KEY_ENV: &str = "EFBX_AES_KEY";

const USAGE: &str = "\
Usage:
  openefb-appbin pack   <SOURCE_DIR> <OUTPUT_BIN> [KEY_OPTIONS]
  openefb-appbin inspect <BIN> [KEY_OPTIONS]
  openefb-appbin unpack  <BIN> <DEST_DIR> [KEY_OPTIONS]

KEY_OPTIONS:
  --key-base64 <KEY>   Base64 aesCode, passed directly
  --key-env <VAR>      Read the Base64 key from VAR (default: EFBX_AES_KEY)";

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error}");
        eprintln!("\n{USAGE}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1);
    let command = args.next().ok_or_else(|| "missing command".to_owned())?;

    match command.as_str() {
        "pack" => {
            let source = args
                .next()
                .ok_or_else(|| "pack requires a source directory".to_owned())?;
            let output = args
                .next()
                .ok_or_else(|| "pack requires an output .bin path".to_owned())?;
            let key_options = KeyOptions::parse(args)?;
            let key = key_options.key()?;
            let archive = pack_dir(Path::new(&source), &key).map_err(|error| error.to_string())?;
            let entries = inspect(&archive, &key).map_err(|error| error.to_string())?;
            if let Some(parent) = Path::new(&output).parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
            }
            fs::write(&output, archive).map_err(|error| error.to_string())?;
            println!("packed {} entries into {output}", entries.len());
            print_entries(&entries);
        }
        "inspect" => {
            let bin = args
                .next()
                .ok_or_else(|| "inspect requires a .bin path".to_owned())?;
            let key_options = KeyOptions::parse(args)?;
            let key = key_options.key()?;
            let bytes = fs::read(&bin).map_err(|error| error.to_string())?;
            let entries = inspect(&bytes, &key).map_err(|error| error.to_string())?;
            println!("{bin}: {} entries", entries.len());
            print_entries(&entries);
        }
        "unpack" => {
            let bin = args
                .next()
                .ok_or_else(|| "unpack requires a .bin path".to_owned())?;
            let destination = args
                .next()
                .ok_or_else(|| "unpack requires a destination directory".to_owned())?;
            let key_options = KeyOptions::parse(args)?;
            let key = key_options.key()?;
            let bytes = fs::read(&bin).map_err(|error| error.to_string())?;
            let entries =
                unpack(&bytes, &key, Path::new(&destination)).map_err(|error| error.to_string())?;
            println!("extracted {} entries into {destination}", entries.len());
            for entry in entries {
                println!("  {entry}");
            }
        }
        other => return Err(format!("unknown command: {other}")),
    }
    Ok(())
}

fn print_entries(entries: &[openefb_appbin::EntryInfo]) {
    for entry in entries {
        println!(
            "  {:<40} {:>10} bytes ({:>10} compressed)",
            entry.name, entry.size, entry.compressed_size
        );
    }
}

struct KeyOptions {
    literal: Option<String>,
    variable: String,
}

impl KeyOptions {
    fn parse(args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut literal = None;
        let mut variable = DEFAULT_KEY_ENV.to_owned();
        let mut args = args;
        while let Some(argument) = args.next() {
            match argument.as_str() {
                "--key-base64" => {
                    literal = Some(
                        args.next()
                            .ok_or_else(|| "--key-base64 requires a value".to_owned())?,
                    );
                }
                "--key-env" => {
                    variable = args
                        .next()
                        .ok_or_else(|| "--key-env requires a variable name".to_owned())?;
                }
                other => return Err(format!("unexpected argument: {other}")),
            }
        }
        Ok(Self { literal, variable })
    }

    fn key(&self) -> Result<Vec<u8>, String> {
        match &self.literal {
            Some(value) => decode_key_base64(value).map_err(|error| error.to_string()),
            None => {
                let value = env::var(&self.variable).map_err(|_| {
                    format!("no key supplied; set {} or use --key-base64", self.variable)
                })?;
                decode_key_base64(&value).map_err(|error| error.to_string())
            }
        }
    }
}
