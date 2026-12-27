//! A site backup's restore (`site_backup::restore`) writes to the database servers through
//! `db_snapshots`: neither knows the other, they meet here.

use std::path::{Path, PathBuf};

use crate::databases::db_snapshots::SiteDatabases;
use crate::sites::site_backup::Databases;

impl Databases for SiteDatabases<'_> {
    fn exists(&self, engine: &str, db: &str) -> Result<bool, String> {
        self.exists(engine, db)
    }

    fn keep(&self, engine: &str, db: &str) -> Result<PathBuf, String> {
        self.keep(engine, db)
    }

    fn listed(&self, engine: &str, db: &str) -> bool {
        self.listed(engine, db)
    }

    fn create(&self, engine: &str, db: &str) -> Result<(), String> {
        self.create(engine, db)
    }

    fn import(&self, engine: &str, db: &str, sql: &Path, existed: bool) -> Result<(), String> {
        self.import(engine, db, sql, existed)
    }

    fn put_back(&self, engine: &str, db: &str, copy: &Path) -> Result<(), String> {
        self.put_back(engine, db, copy)
    }

    fn drop_made(&self, engine: &str, db: &str) -> Result<(), String> {
        self.drop_made(engine, db)
    }

    fn discard(&self, copy: &Path) {
        self.discard(copy)
    }
}
