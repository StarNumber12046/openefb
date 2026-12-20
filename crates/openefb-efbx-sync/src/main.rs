//! The program that syncs the catalogue of the applications of efbX.
//!
//! The program reads the catalogue of the account of the original backend and
//! writes it down for the local backend, so that the home screen of the client
//! app is the same against both.
//!
//! ```text
//! openefb-efbx-sync
//! ```

use std::path::PathBuf;
use std::process::ExitCode;

use openefb_efbx_sync::{run, Options};

fn main() -> ExitCode {
    let arguments = match Arguments::parse(std::env::args().skip(1)) {
        Ok(arguments) => arguments,
        Err(error) => {
            eprintln!("{error}");
            eprintln!();
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if arguments.help {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("the runtime of the tool could not be built: {error}");
            return ExitCode::FAILURE;
        }
    };

    runtime.block_on(async move {
        match run(&arguments.options).await {
            Ok(outcome) => {
                if outcome.renewed {
                    println!("the session of the original backend was renewed");
                }
                println!(
                    "the catalogue of the account {} holds {} applications in an order of {}",
                    outcome.user_id, outcome.apps, outcome.order
                );
                println!(
                    "the catalogue of the store holds {} applications",
                    outcome.store_apps
                );
                println!("the session lives in {}", outcome.session_path.display());
                println!("wrote {}", outcome.catalogue_path.display());
                println!("wrote {}", outcome.store_path.display());
                println!();
                println!("the backend serves the catalogue of each account from its own document.");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("the catalogue could not be synced: {error}");
                ExitCode::FAILURE
            }
        }
    })
}

/// The usage of the program.
const USAGE: &str = "\
the tool that syncs the catalogue of the applications of efbX

usage:
  openefb-efbx-sync [options]

options:
  --auth <path>          the document that holds the session of the tool
                         (default auth.json of the data root; the tool seeds
                         it from the settings of the installed efbX)
  --settings <path>      the settings of the installed efbX that seed the
                         session (default %APPDATA%\\efbX\\Settings.json)
  --data <folder>        the data root of the local backend
                         (default %LOCALAPPDATA%\\openefb\\efbx-backend)
  --stream <name>        the stream of the catalogue of the account
                         (default public)
  --user <id>            the user id of the account of the local backend to
                         write the catalogue for (default derived from the
                         session of the tool)
  --auth-origin <url>    the origin of the session services of the original
                         backend (default https://api2.efbx.io)
  --php-origin <url>     the origin of the catalogue services of the original
                         backend (default https://efbx.io)
  --no-persist           keep the renewed tokens out of the documents
  -h, --help             writes this text";

/// The arguments of the program.
struct Arguments {
    /// The options of the tool.
    options: Options,
    /// Whether the program writes the usage.
    help: bool,
}

impl Arguments {
    /// Reads the arguments of the program.
    fn parse(arguments: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut options = Options::default();
        let mut help = false;
        let mut arguments = arguments.peekable();

        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "-h" | "--help" => help = true,
                "--auth" => {
                    let value = arguments
                        .next()
                        .ok_or_else(|| "--auth needs a path".to_owned())?;
                    options.auth_path = Some(PathBuf::from(value));
                }
                "--settings" => {
                    let value = arguments
                        .next()
                        .ok_or_else(|| "--settings needs a path".to_owned())?;
                    options.settings_path = PathBuf::from(value);
                }
                "--data" => {
                    let value = arguments
                        .next()
                        .ok_or_else(|| "--data needs a folder".to_owned())?;
                    options.data_root = PathBuf::from(value);
                }
                "--stream" => {
                    let value = arguments
                        .next()
                        .ok_or_else(|| "--stream needs a name".to_owned())?;
                    options.stream = value;
                }
                "--user" => {
                    let value = arguments
                        .next()
                        .ok_or_else(|| "--user needs a user id".to_owned())?;
                    options.user_id = Some(value);
                }
                "--auth-origin" => {
                    let value = arguments
                        .next()
                        .ok_or_else(|| "--auth-origin needs an address".to_owned())?;
                    options.auth_origin = value;
                }
                "--php-origin" => {
                    let value = arguments
                        .next()
                        .ok_or_else(|| "--php-origin needs an address".to_owned())?;
                    options.php_origin = value;
                }
                "--no-persist" => options.persist_renewal = false,
                other => return Err(format!("{other} is not an option")),
            }
        }

        Ok(Self { options, help })
    }
}
