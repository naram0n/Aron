//! The library file. Everything is loaded at start; changes go to a writer thread, so the
//! interface never waits for the disk.

use std::{
    path::Path,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
};

use anyhow::{Context, Result};
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition, TableError};
use serde::{Serialize, de::DeserializeOwned};

pub type Table = TableDefinition<'static, u32, &'static [u8]>;
pub const SONGS: Table = TableDefinition::new("songs");
pub const STATS: Table = TableDefinition::new("stats");
pub const PLAYLISTS: Table = TableDefinition::new("playlists");
const META: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");
const COVERS: TableDefinition<u64, &[u8]> = TableDefinition::new("covers");

enum Op {
    Put(Table, u32, Vec<u8>),
    Delete(Table, u32),
    Meta(&'static str, Vec<u8>),
    Cover(u64, Vec<u8>),
    Clear(Table),
    ClearCovers,
    Flush(Sender<()>),
}

pub struct Store {
    db: Arc<Database>,
    /// Separate file: it's a cache that can be rebuilt from the songs.
    covers: Arc<Database>,
    tx: Option<Sender<Op>>,
    writer: Option<JoinHandle<()>>,
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let db =
            Arc::new(Database::create(dir.join("library.db")).context("Couldn't open library.db")?);
        let cover_path = dir.join("covers.db");
        let covers = match Database::create(&cover_path) {
            Ok(db) => db,
            Err(redb::DatabaseError::DatabaseAlreadyOpen) => {
                anyhow::bail!("Bassed is already using this data folder")
            }
            Err(e) => {
                log::warn!("Rebuilding the cover cache: {e}");
                std::fs::remove_file(&cover_path)?;
                Database::create(&cover_path)?
            }
        };
        let covers = Arc::new(covers);
        let (tx, rx) = channel();
        let writer = {
            let (db, covers) = (db.clone(), covers.clone());
            std::thread::Builder::new()
                .name("store".into())
                .spawn(move || write_loop(&db, &covers, &rx))?
        };
        Ok(Self { db, covers, tx: Some(tx), writer: Some(writer) })
    }

    pub fn load<T: DeserializeOwned>(&self, table: Table) -> Result<Vec<(u32, T)>> {
        let read = self.db.begin_read()?;
        let table = match read.open_table(table) {
            Ok(t) => t,
            Err(TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut out = Vec::new();
        for row in table.iter()? {
            let (id, bytes) = row?;
            match serde_json::from_slice(bytes.value()) {
                Ok(value) => out.push((id.value(), value)),
                Err(e) => log::warn!("Skipped a damaged record {}: {e}", id.value()),
            }
        }
        Ok(out)
    }

    pub fn meta<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let table = self.db.begin_read().ok()?.open_table(META).ok()?;
        let bytes = table.get(key).ok()??;
        serde_json::from_slice(bytes.value()).map_err(|e| log::warn!("Can't read {key}: {e}")).ok()
    }

    fn send(&self, op: Op) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(op);
        }
    }
    pub fn put(&self, table: Table, id: u32, value: &impl Serialize) {
        self.send(Op::Put(table, id, to_bytes(value)));
    }
    pub fn delete(&self, table: Table, id: u32) {
        self.send(Op::Delete(table, id));
    }
    pub fn clear(&self, table: Table) {
        self.send(Op::Clear(table));
    }
    pub fn put_meta(&self, key: &'static str, value: &impl Serialize) {
        self.send(Op::Meta(key, to_bytes(value)));
    }
    pub fn clear_covers(&self) {
        self.send(Op::ClearCovers);
    }
    /// Waits until everything sent so far is safely on disk.
    pub fn flush(&self) {
        let (tx, rx) = channel();
        self.send(Op::Flush(tx));
        let _ = rx.recv();
    }

    pub fn covers(&self) -> Covers {
        Covers { db: self.covers.clone(), tx: self.tx.clone().expect("store is open") }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.flush();
        self.tx = None;
        // Other `Covers` handles may still hold a sender, so don't wait for the thread to end.
        self.writer.take();
    }
}

fn to_bytes(value: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(value).expect("our types always serialize")
}

/// Reads covers from any thread.
#[derive(Clone)]
pub struct Covers {
    db: Arc<Database>,
    tx: Sender<Op>,
}

impl Covers {
    pub fn get(&self, key: u64) -> Option<Vec<u8>> {
        let table = self.db.begin_read().ok()?.open_table(COVERS).ok()?;
        table.get(key).ok()?.map(|b| b.value().to_vec())
    }
    pub fn contains(&self, key: u64) -> bool {
        let Ok(read) = self.db.begin_read() else { return false };
        read.open_table(COVERS).is_ok_and(|t| matches!(t.get(key), Ok(Some(_))))
    }
    pub fn put(&self, key: u64, jpeg: Vec<u8>) {
        let _ = self.tx.send(Op::Cover(key, jpeg));
    }
}

fn write_loop(db: &Database, covers: &Database, rx: &Receiver<Op>) {
    while let Ok(first) = rx.recv() {
        // Everything that is already waiting goes into one commit.
        let mut ops = vec![first];
        while ops.len() < 5000
            && let Ok(op) = rx.try_recv()
        {
            ops.push(op);
        }
        let (mut library, mut images, mut waiting) = (Vec::new(), Vec::new(), Vec::new());
        for op in ops {
            match op {
                Op::Cover(..) | Op::ClearCovers => images.push(op),
                Op::Flush(tx) => waiting.push(tx),
                _ => library.push(op),
            }
        }
        if let Err(e) = commit(covers, &images).and_then(|()| commit(db, &library)) {
            log::error!("Couldn't save: {e:#}");
        }
        for tx in waiting {
            let _ = tx.send(());
        }
    }
}

fn commit(db: &Database, ops: &[Op]) -> Result<()> {
    if ops.is_empty() {
        return Ok(());
    }
    let write = db.begin_write()?;
    for op in ops {
        match op {
            Op::Put(table, id, bytes) => {
                write.open_table(*table)?.insert(id, bytes.as_slice())?;
            }
            Op::Delete(table, id) => {
                write.open_table(*table)?.remove(id)?;
            }
            Op::Meta(key, bytes) => {
                write.open_table(META)?.insert(key, bytes.as_slice())?;
            }
            Op::Cover(key, bytes) => {
                write.open_table(COVERS)?.insert(key, bytes.as_slice())?;
            }
            Op::Clear(table) => {
                write.delete_table(*table)?;
            }
            Op::ClearCovers => {
                write.delete_table(COVERS)?;
            }
            Op::Flush(_) => {}
        }
    }
    write.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Song;

    #[test]
    fn survives_a_restart() {
        let dir = crate::test_dir("store");
        let song =
            Song { id: 7, title: "Öh".into(), artists: vec!["A".into()], ..Default::default() };
        {
            let store = Store::open(&dir).unwrap();
            store.put(SONGS, 7, &song);
            store.put(SONGS, 8, &song);
            store.delete(SONGS, 8);
            store.put_meta("session", &vec![1, 2]);
            store.covers().put(5, vec![9]);
            store.flush();
            assert!(store.covers().contains(5));
            assert!(Store::open(&dir).is_err(), "two copies must not write to one library");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        let store = Store::open(&dir).unwrap();
        assert_eq!(store.load::<Song>(SONGS).unwrap(), vec![(7, song)]);
        assert_eq!(store.meta::<Vec<i32>>("session"), Some(vec![1, 2]));
        assert_eq!(store.covers().get(5), Some(vec![9]));
        assert_eq!(store.meta::<Vec<i32>>("other"), None);
    }
}
