//! Two independent CLI processes and real HTTP requests to a disposable loopback fixture.
use cashcraft_engine::db::Db;
use craft_repository_protocol::{Endpoint, Method, Request};
use craft_repository_reference::Reference;
use std::{process::Command, sync::Arc};
use tiny_http::Server;

struct TestDir(std::path::PathBuf);
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn cli_exchanges_private_books() {
    let server = Arc::new(Server::http("127.0.0.1:0").unwrap());
    let origin = format!("http://{}", server.server_addr());
    let mut reference = Reference::new(Default::default());
    let token = reference.add_account();
    let worker = server.clone();
    let handle = std::thread::spawn(move || {
        while let Ok(mut r) = worker.recv() {
            let method = match r.method().as_str() {
                "POST" => Method::Post,
                "GET" => Method::Get,
                "PUT" => Method::Put,
                _ => Method::Delete,
            };
            let token = r
                .headers()
                .iter()
                .find(|h| h.field.equiv("Authorization"))
                .and_then(|h| h.value.as_str().strip_prefix("Bearer "))
                .map(str::to_owned);
            let mut body = Vec::new();
            r.as_reader().read_to_end(&mut body).unwrap();
            let reply = reference.handle(Request { method, path: r.url().to_owned(), token, body });
            r.respond(tiny_http::Response::from_data(reply.body).with_status_code(reply.status)).unwrap();
        }
    });
    let dir = std::env::temp_dir().join(format!(
        "cashcraft-http-{}-{}",
        std::process::id(),
        server.server_addr().to_ip().unwrap().port()
    ));
    std::fs::create_dir(&dir).unwrap();
    let _cleanup = TestDir(dir.clone());
    let run = |file: &str, args: &[&str], ok: bool| {
        let out = Command::new(env!("CARGO_BIN_EXE_cashcraft-cli"))
            .env("CASHCRAFT_LANG", "en")
            .env("CASHCRAFT_PRIVATE", dir.join("private"))
            .env("CASHCRAFT_DB", dir.join(file))
            .env("CASHCRAFT_REPOSITORY", &origin)
            .env("CASHCRAFT_TOKEN", &token)
            .env("CASHCRAFT_PASSPHRASE", "temporary test phrase")
            .env_remove("CASHCRAFT_RECOVERY")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), ok, "{args:?} {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    let repo = |file: &str, args: &[&str], ok: bool| run(file, &[&["data", "repository"][..], args].concat(), ok);
    let recovery = dir.join("recovery");
    repo("first", &["init", recovery.to_str().unwrap()], true);
    repo("first", &["init", recovery.to_str().unwrap()], false);
    run("first", &["accounts", "add", "Bank", "--opening", "12.34"], true);
    let create = repo("first", &["create"], true);
    let out: serde_json::Value = serde_json::from_str(&create).unwrap();
    let id = out["space"].as_str().unwrap();
    assert!(repo("first", &["list"], true).contains(id));
    repo("second", &["clone", id], true);
    repo("second", &["clone", id], false);
    run("second", &["tx", "add", "--account", "Bank", "--amount=-1.05", "--payee", "Test"], true);
    repo("second", &["sync"], true);
    repo("first", &["sync"], true);
    for file in ["first", "second"] {
        let db = Db::open(&dir.join(file)).unwrap().0;
        assert!(db.trial_balance(None).unwrap().is_zero());
        let v = db.verify_ledger().unwrap();
        assert!(v.problems.is_empty());
        assert_eq!(v.entries, 2);
    }
    let export = repo("second", &["export", dir.to_str().unwrap()], true);
    let out: serde_json::Value = serde_json::from_str(&export).unwrap();
    let copy = Db::open(std::path::Path::new(out["file"].as_str().unwrap())).unwrap().0;
    assert!(copy.meta("repository_tracking").is_none());
    assert_eq!(copy.verify_ledger().unwrap().entries, 2);
    assert!(copy.trial_balance(None).unwrap().is_zero());
    drop(copy);
    server.unblock();
    handle.join().unwrap();
}
