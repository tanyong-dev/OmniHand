//! Keep only the hash of a random installation key and its assigned number.
//! One process owns the file. Atomic replacement makes a crash safe to retry.
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Registry {
    path: Option<PathBuf>,
    owners: HashMap<[u8; 32], u32>,
    numbers: HashSet<u32>,
    recent: Vec<Instant>,
}
impl Registry {
    pub fn open(path: PathBuf) -> Result<Self> {
        let mut db = Self::default();
        if path.try_exists()? {
            ensure!(
                path.metadata()?.len() <= 36 * 100_000,
                "invalid registry size"
            );
            let bytes = fs::read(&path)?;
            for row in bytes.chunks(36) {
                ensure!(row.len() == 36, "incomplete device record");
                let n = u32::from_be_bytes(row[..4].try_into()?);
                ensure!(
                    (100_000_000..1_000_000_000).contains(&n)
                        && db.numbers.insert(n)
                        && db.owners.insert(row[4..].try_into()?, n).is_none(),
                    "invalid registry"
                );
            }
        }
        db.path = Some(path);
        Ok(db)
    }
    pub fn number(&mut self, key: &[u8; 32]) -> Result<u32> {
        let hash: [u8; 32] = Sha256::digest(key).into();
        if let Some(n) = self.owners.get(&hash) {
            return Ok(*n);
        }
        self.recent
            .retain(|t| t.elapsed() < Duration::from_secs(60));
        ensure!(
            self.recent.len() < 12 && self.owners.len() < 100_000,
            "registration busy"
        );
        self.recent.push(Instant::now());
        let n = loop {
            let id = 100_000_000
                + getrandom::u32().map_err(|_| anyhow::anyhow!("no entropy"))? % 900_000_000;
            if !self.numbers.contains(&id) {
                break id;
            }
        };
        if let Some(path) = &self.path {
            let tmp = path.with_extension("new");
            let mut file = std::io::BufWriter::new(fs::File::create(&tmp)?);
            for (owner, number) in self.owners.iter().chain(std::iter::once((&hash, &n))) {
                file.write_all(&number.to_be_bytes())?;
                file.write_all(owner)?;
            }
            file.flush()?;
            file.get_ref().sync_all()?;
            fs::rename(tmp, path)?;
            fs::File::open(path.parent().unwrap())?.sync_all()?;
        }
        self.owners.insert(hash, n);
        self.numbers.insert(n);
        Ok(n)
    }
}
#[test]
fn allocation_survives_restart() -> Result<()> {
    let path = std::env::temp_dir().join(format!("signal-{}.db", std::process::id()));
    let mut db = Registry::open(path.clone())?;
    let a = db.number(&[1; 32])?;
    let b = db.number(&[2; 32])?;
    assert_ne!(a, b);
    let mut reopened = Registry::open(path.clone())?;
    assert_eq!(a, reopened.number(&[1; 32])?);
    assert_eq!(b, reopened.number(&[2; 32])?);
    assert!(!fs::read(&path)?.windows(32).any(|w| w == [1; 32]));
    fs::remove_file(path)?;
    Ok(())
}
