//! The program that runs the backend of efbX.
//!
//! The program serves every route of the services of efbX on one address, so
//! that the client app switches to the backend with one address.
//!
//! ```text
//! openefb-efbx-backend --bind 127.0.0.1:35811 --data %LOCALAPPDATA%\openefb\efbx-backend
//! ```
//!
//! The address of the backend is `http://127.0.0.1:35811/` by default. The
//! client app reads it from the environment variable `OPENEFB_ORIGIN_EFBX`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use openefb_efbx_backend::{ServerConfig, ServerHandle};

/// The program that runs the backend of efbX.
fn main() -> ExitCode {
    let arguments = Arguments::parse(std::env::args().skip(1));
    let arguments = match arguments {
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

    let mut config = ServerConfig::default();
    if let Some(bind) = arguments.bind {
        config.bind_addr = bind;
    }
    if let Some(root) = arguments.data {
        config.data_root = root;
    }
    if let Some(base) = arguments.public_base {
        config.public_base = base;
    }
    if let Some(connector) = arguments.connector_origin {
        config.connector_origin = connector;
    }
    if let Some(aes_code) = arguments.aes_code {
        config.aes_code = Some(aes_code);
    }
    if arguments.no_adopt {
        config.adopt_sessions = false;
    }
    if config.aes_code.is_none() {
        let file = config
            .data_root
            .join(openefb_efbx_backend::ARCHIVE_KEY_FILE_NAME);
        if file.is_file() {
            println!(
                "the key of the encrypted archives comes from {}",
                file.display()
            );
        }
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("the runtime of the backend could not be built: {error}");
            return ExitCode::FAILURE;
        }
    };

    runtime.block_on(async move {
        let mut server = match ServerHandle::start(config).await {
            Ok(server) => server,
            Err(error) => {
                eprintln!("the backend of efbX could not start: {error}");
                return ExitCode::FAILURE;
            }
        };

        println!(
            "the backend of efbX listens on http://{}/",
            server.local_addr
        );
        println!();
        println!("point the client app at it with:");
        println!("  set OPENEFB_ORIGIN_EFBX=http://{}/", server.local_addr);

        // The program waits until the pilot stops it.
        let _ = tokio::signal::ctrl_c().await;

        server.stop();
        ExitCode::SUCCESS
    })
}

/// The usage of the program.
const USAGE: &str = "\
the backend of efbX

usage:
  openefb-efbx-backend [options]

options:
  --bind <address>       the address that the backend listens on
                         (default 127.0.0.1:35811)
  --data <folder>        the folder that holds the documents of the backend
  --public-base <url>    the address that the backend writes into the answers
                         that carry an absolute address
  --connector <url>      the address of the connector that the portal of the
                         account asks for the identity of the installation
                         (default http://localhost:35810)
  --aes-code <base64>   the key of the encrypted application archives that
                         the accounts receive (default the key of the
                         environment variable OPENEFB_EFBX_AES_CODE, or the
                         file aes-code.txt of the data root)
  --no-adopt            refuse the sessions that the backend does not know,
                         the way the original backend does
  -h, --help             writes this text";

/// The arguments of the program.
struct Arguments {
    /// The address that the backend listens on.
    bind: Option<SocketAddr>,
    /// The folder that holds the documents of the backend.
    data: Option<PathBuf>,
    /// The address that the backend writes into its answers.
    public_base: Option<String>,
    /// The address of the connector that the portal of the account asks.
    connector_origin: Option<String>,
    /// The key of the encrypted application archives.
    aes_code: Option<String>,
    /// Whether the backend refuses the sessions that it does not know.
    no_adopt: bool,
    /// Whether the program writes the usage.
    help: bool,
}

impl Arguments {
    /// Reads the arguments of the program.
    fn parse(arguments: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut parsed = Self {
            bind: None,
            data: None,
            public_base: None,
            connector_origin: None,
            aes_code: None,
            no_adopt: false,
            help: false,
        };
        let mut arguments = arguments.peekable();

        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "-h" | "--help" => parsed.help = true,
                "--bind" => {
                    let value = arguments
                        .next()
                        .ok_or_else(|| "--bind needs an address".to_owned())?;
                    parsed.bind = Some(
                        value
                            .parse()
                            .map_err(|_| format!("{value} is not an address"))?,
                    );
                }
                "--data" => {
                    let value = arguments
                        .next()
                        .ok_or_else(|| "--data needs a folder".to_owned())?;
                    parsed.data = Some(PathBuf::from(value));
                }
                "--public-base" => {
                    let value = arguments
                        .next()
                        .ok_or_else(|| "--public-base needs an address".to_owned())?;
                    parsed.public_base = Some(value);
                }
                "--connector" => {
                    let value = arguments
                        .next()
                        .ok_or_else(|| "--connector needs an address".to_owned())?;
                    parsed.connector_origin = Some(value);
                }
                "--aes-code" => {
                    let value = arguments
                        .next()
                        .ok_or_else(|| "--aes-code needs a key".to_owned())?;
                    parsed.aes_code = Some(value);
                }
                "--no-adopt" => parsed.no_adopt = true,
                other => return Err(format!("{other} is not an option")),
            }
        }

        Ok(parsed)
    }
}
