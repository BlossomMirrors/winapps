use std::io::Read;
use std::path::Path;

use anyhow::{Result, bail};
use fs_err::File;
use hex::encode;
use md5::Md5;
use sha1::Sha1;
use sha2::digest::DynDigest;
use sha2::{Sha224, Sha256, Sha384, Sha512};

pub(super) struct Checksum {
    kind: String,
    expected: String,
    pub(super) hasher: Box<dyn DynDigest>,
}

impl Checksum {
    pub(super) fn new(checksum: &str) -> Result<Self> {
        let Some((kind, expected)) = checksum.split_once(':') else {
            bail!("Invalid checksum, expected format (type:hash) ");
        };
        let hasher: Box<dyn DynDigest> = match kind.to_lowercase().as_str() {
            "md5" => Box::new(Md5::default()),
            "sha1" => Box::new(Sha1::default()),
            "sha224" => Box::new(Sha224::default()),
            "sha256" => Box::new(Sha256::default()),
            "sha384" => Box::new(Sha384::default()),
            "sha512" => Box::new(Sha512::default()),
            other => bail!("unsupported hash type {other}"),
        };
        Ok(Checksum {
            kind: kind.to_string(),
            expected: expected.trim().to_string(),
            hasher,
        })
    }

    pub(super) fn verify(&mut self) -> Result<()> {
        if !encode(self.hasher.finalize_reset()).eq_ignore_ascii_case(&self.expected) {
            bail!("{} checksum mismatch ", capitalize(&self.kind));
        }
        Ok(())
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| {
            first
                .to_uppercase()
                .chain(chars.flat_map(char::to_lowercase))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn verify(path: &Path, checksum: &str) -> Result<()> {
    let mut checksum = Checksum::new(checksum)?;
    let mut file = File::open(path)?;
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        checksum.hasher.update(&buffer[..read]);
    }
    checksum.verify()
}
