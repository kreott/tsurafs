use clap::Parser;
use tsura::types::TsuraError;

/// Simple tool that formats an image file to the Tsura filesystem
#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
struct Args {
    /// Path to the image file (-p /home/user/test.img)
    #[arg(short, long, default_value_t = "disk.img".to_string())]
    path: String,

    /// Size in 1024-byte blocks
    #[arg(default_value_t = 100)]
    size: u64,
}

fn main() -> Result<(), TsuraError> {
    let args = Args::parse();

    tsura::Filesystem::create_new_image(args.size, &args.path)?;

    println!(
        "Creating image at {:?} with {} blocks ({} bytes)",
        args.path,
        args.size,
        args.size * 1024
    );

    Ok(())
}
