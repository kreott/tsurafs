use clap::Parser;
use fuser::Config;
use fuser::MountOption;

mod fuse;
mod tsura_impl;

/// Simple CLI tool to interact with the Tsura filesystem through a FUSE driver.
#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
struct Args {
    /// Path to the image file (-p /home/user/test.img)
    path: String,

    /// Path to the mountpoint of the image
    #[arg(default_value_t = "/mnt/tsurafs".to_string())]
    mountpoint: String,
}

fn main() {
    env_logger::init();

    let args = Args::parse();

    let image_path = args.path;
    let mountpoint = args.mountpoint;

    let fs = tsura_impl::TsuraFs::new(&image_path);

    let mut config = Config::default();
    config.mount_options = vec![
        MountOption::FSName("tsura_fs".to_string()),
        MountOption::AutoUnmount,
    ];
    config.acl = fuser::SessionACL::RootAndOwner;

    println!("Mounting filesystem at {}", mountpoint);
    fuser::mount(fs, mountpoint, &config).unwrap();
}
