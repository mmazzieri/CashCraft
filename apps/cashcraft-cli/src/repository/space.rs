//! Write immutable records first. One final head change publishes the entire ledger.
//! A racing device invalidates the plan before any stale head or removal can be sent.
use super::books::Book;
use anyhow::{Context, Result, ensure};
use cashcraft_engine::i18n::tr;
use craft_repository_client::{Error, Replica, Resolution, Session, Space, SpaceKeys, SyncState, sealed_len, sync};
use craft_repository_protocol::{Endpoint, Limits};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

type Records = BTreeMap<String, String>;
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Cache {
    state: SyncState,
    records: Records,
}
#[derive(Serialize, Deserialize)]
struct Head {
    format: u32,
    pages: Vec<String>,
    #[serde(default)]
    receipts: BTreeMap<String, String>,
}

impl Replica for Cache {
    fn apply(&mut self, id: &str, data: Option<&[u8]>) -> Result<(), Error> {
        if let Some(data) = data {
            let value =
                std::str::from_utf8(data).map_err(|_| Error::Tampered(tr("invalid CashCraft record").into()))?;
            self.records.insert(id.to_owned(), value.to_owned());
        } else {
            self.records.remove(id);
        }
        Ok(())
    }
    fn resolve(&mut self, _: &str, _: Option<&[u8]>, _: Option<&[u8]>) -> Result<Resolution, Error> {
        Err(retry())
    }
}
fn retry() -> Error {
    Error::Refused(tr("another device wrote during sync. Retry sync").into())
}
struct Unchanged;
impl Replica for Unchanged {
    fn apply(&mut self, _: &str, _: Option<&[u8]>) -> Result<(), Error> {
        Err(retry())
    }
    fn resolve(&mut self, _: &str, _: Option<&[u8]>, _: Option<&[u8]>) -> Result<Resolution, Error> {
        Err(retry())
    }
}

fn head(keys: &SpaceKeys) -> Result<String> {
    Ok(keys.record_id(b"cashcraft/head")?)
}
fn object(keys: &SpaceKeys, records: &mut Records, value: String) -> Result<String> {
    let id = keys.record_id(value.as_bytes())?;
    records.insert(id.clone(), value);
    Ok(id)
}
fn fetch<'a>(keys: &SpaceKeys, records: &'a Records, id: &str) -> Result<&'a str> {
    let data = records.get(id).context(tr("incomplete CashCraft snapshot"))?;
    ensure!(keys.record_id(data.as_bytes())? == id, tr("CashCraft record mismatch"));
    Ok(data)
}
fn encode(keys: &SpaceKeys, book: &Book, receipts: BTreeMap<String, String>) -> Result<Records> {
    let mut records = Records::new();
    let mut ids = Vec::new();
    for pair in book {
        ids.push(object(keys, &mut records, serde_json::to_string(&pair)?)?);
    }
    let mut pages = Vec::new();
    for page in ids.chunks(512) {
        pages.push(object(keys, &mut records, serde_json::to_string(page)?)?);
    }
    records.insert(head(keys)?, serde_json::to_string(&Head { format: 15, pages, receipts })?);
    Ok(records)
}

impl Cache {
    pub fn receipts(&self, keys: &SpaceKeys) -> Result<BTreeMap<String, String>> {
        match self.records.get(&head(keys)?) {
            Some(data) => Ok(serde_json::from_str::<Head>(data)?.receipts),
            None => Ok(BTreeMap::new()),
        }
    }
    pub fn has_head(&self, keys: &SpaceKeys) -> Result<bool> {
        Ok(self.records.contains_key(&head(keys)?))
    }
    pub fn book(&self, keys: &SpaceKeys) -> Result<Book> {
        let mut book = Book::new();
        let data = self.records.get(&head(keys)?).context(tr("initial upload has not finished"))?;
        let root: Head = serde_json::from_str(data)?;
        ensure!(root.format == 15, tr("unsupported CashCraft format"));
        for page in root.pages {
            let ids: Vec<String> = serde_json::from_str(fetch(keys, &self.records, &page)?)?;
            for id in ids {
                let (k, item) = serde_json::from_str(fetch(keys, &self.records, &id)?)?;
                ensure!(book.insert(k, item).is_none(), tr("duplicate CashCraft record"));
            }
        }
        Ok(book)
    }

    pub fn receive<E: Endpoint>(&mut self, s: &mut Session<E>, space: &mut Space) -> Result<usize> {
        let mut state = std::mem::take(&mut self.state);
        let seq = state.seq;
        ensure!(state.pending() == 0, "unexpected pending network writes");
        let report = match sync(s, space, &mut state, self) {
            Err(Error::Server { status: 410, .. }) if seq > 0 => {
                self.records.clear();
                state = SyncState::default();
                let full = sync(s, space, &mut state, self)?;
                ensure!(state.seq >= seq, tr("repository history went backwards"));
                full
            }
            other => other?,
        };
        ensure!(state.seq == seq || report.received > 0, "empty change set");
        self.state = state;
        Ok(report.received)
    }

    pub fn send<E: Endpoint>(
        &mut self,
        s: &mut Session<E>,
        space: &mut Space,
        book: &Book,
        receipt: Option<(&str, &str)>,
    ) -> Result<usize> {
        let mut receipts = self.receipts(&space.keys)?;
        if let Some((device, token)) = receipt {
            receipts.insert(device.into(), token.into());
        }
        let target = encode(&space.keys, book, receipts)?;
        let head = head(&space.keys)?;
        let limits = s.info()?.limits;
        let mut stage = Batch { session: s, space, state: &mut self.state, limits, count: 0, bytes: 0 };
        for (id, data) in &target {
            if id != &head && !self.records.contains_key(id) {
                stage.add(id, Some(data))?;
            }
        }
        stage.flush()?;
        if self.records.get(&head) != target.get(&head) {
            stage.add(&head, Some(target.get(&head).context("missing head")?))?;
            stage.flush()?;
        }
        for id in self.records.keys().filter(|id| !target.contains_key(*id)) {
            stage.add(id, None)?;
        }
        stage.flush()?;
        self.records = target;
        Ok(stage.count)
    }
}
struct Batch<'a, E: Endpoint> {
    session: &'a mut Session<E>,
    space: &'a mut Space,
    state: &'a mut SyncState,
    limits: Limits,
    count: usize,
    bytes: u64,
}
impl<E: Endpoint> Batch<'_, E> {
    fn flush(&mut self) -> Result<()> {
        if self.state.pending() > 0 {
            let report = sync(self.session, self.space, self.state, &mut Unchanged)?;
            self.count += report.sent;
            self.bytes = 0;
        }
        Ok(())
    }
    fn add(&mut self, id: &str, value: Option<&String>) -> Result<()> {
        let n = value.map_or(0, |v| sealed_len(v.len()) as u64);
        ensure!(
            self.limits.max_commit_records >= 2
                && n <= self.limits.max_record_bytes
                && n + 1024 <= self.limits.max_commit_bytes,
            tr("CashCraft record exceeds server limits")
        );
        if self.state.pending() as u64 + 2 > self.limits.max_commit_records
            || self.bytes + n + 1024 > self.limits.max_commit_bytes
        {
            self.flush()?;
        }
        self.state.stage(id, value.map(String::as_bytes))?;
        self.bytes += n;
        Ok(())
    }
}
