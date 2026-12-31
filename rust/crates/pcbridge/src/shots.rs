//! Links to screenshots, for a client that cannot show a picture to its model:
//! `https://<host>/shot/<token>.png`.
//!
//! The token alone opens it, without a login, so it has 128 bits and a short
//! life. It works more than once: a phone asks again when it shows a preview.
//! The links are only in memory and end with the daemon.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use crate::config::Config;
use crate::desktop::{capture, recording};
use crate::jobs::now;

pub struct Store {
    cfg: Arc<Config>,
    pub folder: PathBuf,
    /// A file, and when its link ends.
    links: Mutex<HashMap<String, (PathBuf, f64)>>,
}

impl Store {
    pub fn new(cfg: Arc<Config>) -> io::Result<Self> {
        let folder = cfg.state_dir.join("shots");
        fs::create_dir_all(&folder)?;
        let store = Self {
            cfg,
            folder,
            links: Mutex::default(),
        };
        store.sweep();
        Ok(store)
    }

    fn links(&self) -> MutexGuard<'_, HashMap<String, (PathBuf, f64)>> {
        self.links.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes a link to this file: its token and its address.
    pub fn publish(&self, file: &Path) -> io::Result<(String, String)> {
        fs::metadata(file)?;
        self.sweep();
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let token = URL_SAFE_NO_PAD.encode(random);
        let life = self.cfg.desktop.shot_ttl_seconds.max(10) as f64;
        self.links()
            .insert(token.clone(), (file.into(), now() + life));
        let url = format!(
            "{}/shot/{token}.png",
            self.cfg.public_url.trim_end_matches('/')
        );
        Ok((token, url))
    }

    /// The file behind this token. A link that ended and one that never was
    /// give the same answer.
    #[must_use]
    pub fn find(&self, token: &str) -> Option<PathBuf> {
        let mut links = self.links();
        links.retain(|_, (_, until)| *until > now());
        links
            .get(token)
            .map(|(file, _)| file.clone())
            .filter(|file| file.exists())
    }

    /// Deletes what is older than `[desktop] shot_keep_hours`: pictures, their
    /// records and recordings; and what killed captures left, whatever that
    /// setting says. How many went.
    pub fn sweep(&self) -> usize {
        let at = now();
        self.links().retain(|_, (_, until)| *until > at);
        let mut gone = capture::sweep_staging(&self.folder, at);
        let hours = self.cfg.desktop.shot_keep_hours;
        if hours <= 0 {
            return gone;
        }
        gone += recording::sweep(&self.cfg, Some(at));
        let oldest = at - hours as f64 * 3600.0;
        let files = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        for file in files.map(|file| file.path()) {
            let ours = file
                .extension()
                .is_some_and(|end| end == "png" || end == "json");
            let old = || capture::changed(&file).is_some_and(|changed| changed < oldest);
            if ours && old() && fs::remove_file(&file).is_ok() {
                gone += 1;
            }
        }
        gone
    }

    /// How many links work, and how many pictures there are.
    #[must_use]
    pub fn counts(&self) -> (usize, usize) {
        let live = self
            .links()
            .values()
            .filter(|(_, until)| *until > now())
            .count();
        let files = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        let is_png = |path: PathBuf| path.extension().is_some_and(|end| end == "png");
        (live, files.filter(|file| is_png(file.path())).count())
    }
}
