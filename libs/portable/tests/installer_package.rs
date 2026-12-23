#[path = "../src/bin_reader.rs"]
mod bin_reader;
#[path = "../src/decompress.rs"]
mod decompress;
#[path = "../src/installer_package.rs"]
mod installer_package;

#[path = "../src/package_format.rs"]
mod package_format;

use bin_reader::InstallerPackage;
#[path = "support/decoder_no_panic.rs"]
mod decoder_no_panic;
