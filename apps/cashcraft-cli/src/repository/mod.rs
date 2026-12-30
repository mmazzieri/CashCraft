//! Explicit file operations, kept out of MCP. Credentials never come from the data file.
mod books;
mod http;
mod space;
use anyhow::{Context, Result, ensure};
use cashcraft_engine::i18n::tr;
use cashcraft_engine::{
    db::Db,
    i18n::lang,
    store::{self, Home, Use},
};
use clap::{Subcommand, ValueEnum};
use craft_repository_client::{AccountKey, KdfParams, KeyRing, RecoveryKey, Session, Space};
use craft_repository_protocol::{Endpoint, is_space_id};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Initialize keys once for an existing server account. Save the recovery key in a new private file
    Init { recovery_file: PathBuf },
    /// Show CashCraft space IDs on this account
    List,
    /// Connect this local book to a new space and upload it
    Create,
    /// Download a space to a new private file, without replacing an existing file
    Clone { space: String },
    /// Exchange changes. Conflicting records require a choice and both versions are backed up
    Sync {
        #[arg(long, value_enum, requires = "review")]
        resolve: Option<Choice>,
        /// Review code from the failed sync, valid only for the versions inspected
        #[arg(long, requires = "resolve")]
        review: Option<String>,
    },
    /// Show local connection and pending ledger entries without contacting the server
    Status,
    /// Make a verified standalone local copy without a repository connection
    Export { folder: PathBuf },
}
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Choice {
    Local,
    Remote,
}

#[derive(Serialize, Deserialize)]
struct Binding {
    url: String,
    space: String,
    cache: space::Cache,
    uploading: bool,
    device: String,
    pending: Vec<Publication>,
}

#[derive(Serialize, Deserialize)]
struct Publication {
    token: String,
    local: books::Book,
    published: books::Book,
}

fn nonce() -> Result<String> {
    Ok(craft_repository_client::SpaceKeys::new_record_id()?)
}
fn load(db: &Db) -> Result<Option<Vec<u8>>> {
    Ok(db.conn.query_row("SELECT state FROM repository_state WHERE id=1", [], |r| r.get(0)).optional()?)
}
fn save(db: &Db, b: &Binding) -> Result<()> {
    db.conn.execute(
        "INSERT INTO repository_state(id,state) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET state=excluded.state",
        [serde_json::to_vec(b)?],
    )?;
    db.set_meta("repository_tracking", "1")?;
    Ok(())
}
fn bind(db: &Db, url: &str, space: &Space) -> Result<()> {
    db.atomically(|| {
        ensure!(load(db)?.is_none(), tr("book already connected"));
        db.start_entry_tracking()?;
        save(
            db,
            &Binding {
                url: url.into(),
                space: space.keys.space().into(),
                cache: space::Cache::default(),
                uploading: true,
                device: nonce()?,
                pending: vec![],
            },
        )?;
        db.conn.execute("UPDATE repository_state SET issuer=1 WHERE id=1", [])?;
        Ok(())
    })
}
fn verify(book: &books::Book) -> Result<Db> {
    let db = Db::open_in_memory()?;
    books::transaction(&db, || books::replace(&db, book))?;
    Ok(db)
}
fn checkout<E: Endpoint>(s: &mut Session<E>, space: &mut Space, url: &str) -> Result<Db> {
    let mut cache = space::Cache::default();
    cache.receive(s, space)?;
    let db = verify(&cache.book(&space.keys)?)?;
    save(
        &db,
        &Binding {
            url: url.into(),
            space: space.keys.space().into(),
            cache,
            uploading: false,
            device: nonce()?,
            pending: vec![],
        },
    )?;
    Ok(db)
}
fn transfer<E: Endpoint>(
    db: &Db,
    s: &mut Session<E>,
    space: &mut Space,
    url: &str,
    resolution: Option<(Choice, &str)>,
    dir: &Path,
) -> Result<Value> {
    // Keep a second sync process from superseding an in-flight publication intent.
    // Ordinary edits remain possible while the network is in use.
    let _lock = if let Some(path) = &db.path {
        let mut name = path.canonicalize()?.into_os_string();
        name.push(".repository-lock");
        let lock = OpenOptions::new().create(true).truncate(false).write(true).open(name)?;
        lock.try_lock().context(tr("cannot lock this book for synchronization"))?;
        Some(lock)
    } else {
        None
    };
    let (mut before, local, markers) = db.atomically(|| {
        Ok((load(db)?.context(tr("book not connected"))?, books::read(db)?, db.pending_entries(u32::MAX)?))
    })?;
    let mut b: Binding = serde_json::from_slice(&before)?;
    ensure!(url == b.url && space.keys.space() == b.space, tr("wrong server or space"));
    let mut base = if b.uploading { books::Book::new() } else { b.cache.book(&space.keys)? };
    let received = b.cache.receive(s, space)?;
    let remote =
        if b.uploading && !b.cache.has_head(&space.keys)? { books::Book::new() } else { b.cache.book(&space.keys)? };
    // The head and receipt are one server write. Even if its reply was lost and another
    // device has since published, replay only edits made after our attempted publication.
    let mut effective = local.clone();
    let receipts = b.cache.receipts(&space.keys)?;
    let confirmed = std::mem::take(&mut b.pending).into_iter().find(|p| receipts.get(&b.device) == Some(&p.token));
    if let Some(p) = &confirmed {
        base = p.published.clone();
        effective = base.clone();
        for key in p.local.keys().chain(local.keys()) {
            if p.local.get(key) != local.get(key) {
                if let Some(value) = local.get(key) {
                    effective.insert(key.clone(), value.clone());
                } else {
                    effective.remove(key);
                }
            }
        }
    }
    let review = space.keys.record_id(&serde_json::to_vec(&(&base, &effective, &remote))?)?;
    if let Some((_, code)) = resolution {
        ensure!(code == review, tr("book changed since conflict review. Run sync again"));
    }
    let (merged, conflicts) = books::merge(&base, &effective, &remote, resolution.map(|v| v.0))?;
    if resolution.is_none() && !conflicts.is_empty() {
        anyhow::bail!(
            "conflicts: {}. Inspect the books, then use --resolve local or --resolve remote with --review {review}",
            conflicts.iter().take(20).cloned().collect::<Vec<_>>().join(", ")
        );
    }
    let checked = verify(&merged)?;
    checked.revalue_repository()?;
    let merged = books::read(&checked)?;
    let backups = if !conflicts.is_empty() {
        let left = verify(&local)?.copy_into(dir, "local-conflict")?;
        let right = verify(&remote)?.copy_into(dir, "remote-conflict")?;
        vec![left, right]
    } else {
        vec![]
    };
    let token = nonce()?;
    let receipt = if merged != remote {
        let mut durable: Binding = serde_json::from_slice(&before)?;
        durable.pending = confirmed.into_iter().collect();
        durable.pending.push(Publication { token: token.clone(), local: local.clone(), published: merged.clone() });
        db.atomically(|| {
            ensure!(
                load(db)?.as_deref() == Some(&before) && books::read(db)? == local,
                tr("the local file changed during sync. Retry sync")
            );
            save(db, &durable)
        })?;
        before = serde_json::to_vec(&durable)?;
        Some((b.device.as_str(), token.as_str()))
    } else {
        None
    };
    let sent = b.cache.send(s, space, &merged, receipt)?;
    b.uploading = false;
    books::transaction(db, || {
        ensure!(
            load(db)?.as_deref() == Some(&before) && books::read(db)? == local,
            tr("the local file changed during sync. Retry sync")
        );
        if merged != local {
            books::replace(db, &merged)?;
        }
        for marker in &markers {
            ensure!(db.acknowledge_entry(marker)?, tr("a queued entry changed. Retry sync"));
        }
        save(db, &b)
    })?;
    Ok(json!({"space":b.space,"sent":sent,"received":received,"conflicts":conflicts,"backups":backups}))
}

fn env(name: &str) -> Result<String> {
    let s = std::env::var(name).with_context(|| format!("set {name}"))?;
    ensure!(!s.is_empty(), "empty {name}");
    Ok(s)
}
fn unlock<E: Endpoint>(s: &mut Session<E>) -> Result<AccountKey> {
    if let Ok(key) = std::env::var("CASHCRAFT_RECOVERY") {
        Ok(s.unlock_with_recovery(&RecoveryKey::parse(&key)?)?)
    } else {
        Ok(s.unlock(&env("CASHCRAFT_PASSPHRASE")?)?)
    }
}
fn init<E: Endpoint>(s: &mut Session<E>, file: &Path, pass: &str) -> Result<Value> {
    ensure!(s.key_ring()?.is_none(), tr("account already initialized"));
    let (ring, _, recovery) = KeyRing::create(pass, KdfParams::DEFAULT)?;
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut out = opts.open(file)?;
    writeln!(out, "{recovery}")?;
    out.sync_all()?;
    s.put_key_ring(&ring)?;
    Ok(json!({"initialized":true,"recovery_file":file}))
}
fn open<E: Endpoint>(s: &mut Session<E>, id: &str) -> Result<Space> {
    ensure!(
        is_space_id(id) && s.spaces()?.iter().any(|(i, a)| i == id && a == "cashcraft"),
        tr("unknown CashCraft space")
    );
    let account = unlock(s)?;
    Ok(s.open_space(&account, id)?)
}

fn action(home: &Home, path: &Path, asked: Use, cmd: Command) -> Result<Value> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let local = || -> Result<Db> {
        ensure!(
            !store::way(home, path, asked).0
                && !store::way(home, path, Use::Auto).0
                && !store::Shared::new(home, path).copy().exists(),
            tr("use a private local file")
        );
        let o = store::open(home, path, asked, lang(), true)?;
        ensure!(o.shared.is_none(), tr("use a private local file"));
        Ok(o.db)
    };
    if let Command::Export { folder } = cmd {
        let db = local()?;
        let book = db.atomically(|| books::read(&db))?;
        let file = verify(&book)?.copy_into(&folder, "standalone")?;
        return Ok(json!({"file":file}));
    }
    if matches!(cmd, Command::Status) {
        let db = local()?;
        let b = load(&db)?.map(|v| serde_json::from_slice::<Binding>(&v)).transpose()?;
        return Ok(json!({"space":b.as_ref().map(|b|&b.space),"url":b.as_ref().map(|b|&b.url),
            "initial_upload":b.is_some_and(|b|b.uploading),"queued_entries":db.pending_entries(u32::MAX)?.len()}));
    }
    let url = http::origin(&env("CASHCRAFT_REPOSITORY")?)?;
    let mut s = Session::new(http::Http::new(&url)?, &env("CASHCRAFT_TOKEN")?);
    s.info()?;
    match cmd {
        Command::Init { recovery_file } => init(&mut s, &recovery_file, &env("CASHCRAFT_PASSPHRASE")?),
        Command::List => Ok(
            json!({"spaces":s.spaces()?.into_iter().filter_map(|(id,app)|(app=="cashcraft").then_some(id)).collect::<Vec<_>>()}),
        ),
        Command::Clone { space } => {
            ensure!(
                !path.try_exists()?
                    && !store::way(home, path, asked).0
                    && !store::way(home, path, Use::Auto).0
                    && !store::Shared::new(home, path).copy().exists(),
                tr("choose a new private local file")
            );
            let mut remote = open(&mut s, &space)?;
            let db = checkout(&mut s, &mut remote, &url)?;
            let part = db.copy_into(dir, "checkout")?;
            std::fs::hard_link(&part, path)?;
            std::fs::remove_file(part)?;
            Ok(json!({"space":space,"file":path}))
        }
        Command::Create => {
            let db = local()?;
            ensure!(load(&db)?.is_none(), tr("book already connected"));
            verify(&books::read(&db)?)?;
            let account = unlock(&mut s)?;
            let mut space = s.create_space(&account, "cashcraft")?;
            bind(&db, &url, &space)?;
            transfer(&db, &mut s, &mut space, &url, None, dir)
                .context(tr("book connected. Use sync to resume the initial upload"))
        }
        Command::Sync { resolve, review } => {
            let db = local()?;
            let b: Binding = serde_json::from_slice(&load(&db)?.context(tr("book not connected"))?)?;
            ensure!(url == b.url, tr("wrong repository URL"));
            let mut space = open(&mut s, &b.space)?;
            transfer(&db, &mut s, &mut space, &url, resolve.zip(review.as_deref()), dir)
        }
        Command::Status | Command::Export { .. } => anyhow::bail!(tr("unexpected command")),
    }
}
pub fn run(home: &Home, path: &Path, asked: Use, cmd: Command, as_json: bool) -> Result<()> {
    let result = action(home, path, asked, cmd)?;
    if as_json {
        println!("{result}");
    } else {
        println!("{}", serde_json::to_string_pretty(&result)?);
    }
    Ok(())
}
#[cfg(test)]
mod tests;
