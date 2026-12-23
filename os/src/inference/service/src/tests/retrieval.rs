// SPDX-License-Identifier: MPL-2.0

//! Run the qualified encoder behind the real Unix inference transport.
//! Only the fixture writer has access to the underlying store.

use crate::encoder::EmbeddingModel;
use protocol::history::Hash;
use std::{
    fs,
    os::unix::{fs::MetadataExt, net::UnixListener},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
use store::{
    Key, Store, Written,
    api::inference::{EmbedRequest, Embedding, Feed, GenerateRequest, Next, Reply, Token, Turn},
    api::store::{CacheRequest, MatchField, RecallRequest},
    client::Client,
    server::{self, Asker, Models},
};

struct Service {
    model: EmbeddingModel,
    digest: String,
    observed: Arc<Mutex<Vec<String>>>,
}

impl Models for Service {
    fn embed(&self, r: &EmbedRequest, _: &Asker) -> Result<Embedding, String> {
        if r.sha256 != self.digest || r.model != "local" {
            return Err("unrecognized encoder".into());
        }
        self.observed.lock().unwrap().push(r.text.clone());
        Ok(Embedding {
            sha256: self.digest.clone(),
            values: self.model.embed(&r.text)?,
        })
    }

    fn generate(
        &self,
        _: &GenerateRequest,
        _: &Asker,
        _: &mut dyn FnMut(Token) -> bool,
    ) -> Result<(), String> {
        panic!("unexpected generation")
    }
    fn chat(
        &self,
        _: Turn,
        _: &Asker,
        _: &mut dyn FnMut() -> Option<String>,
        _: &mut dyn FnMut(Reply) -> bool,
    ) -> Result<(), String> {
        panic!("unexpected chat")
    }
    fn seat(
        &self,
        _: &str,
        _: &Asker,
        _: &mut dyn FnMut() -> Option<Feed>,
        _: &mut dyn FnMut(Next) -> bool,
        _: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        panic!("unexpected seat")
    }
}

fn socket(role: &str) -> (std::path::PathBuf, UnixListener, u32) {
    let path = std::env::temp_dir().join(format!("idx-{}-{role}", std::process::id()));
    let listener = UnixListener::bind(&path).unwrap();
    let uid = fs::metadata(&path).unwrap().uid();
    (path, listener, uid)
}
#[test]
#[ignore = "make encoder BGE_GGUF=... with the verified offline conversion"]
fn reader() {
    let file = Arc::new(fs::read(std::env::var_os("BGE_GGUF").unwrap()).unwrap());
    let digest = Hash::of(&file).to_string();
    assert_eq!(
        digest,
        "476968deea5e8b98439c1dce2f6e38580a39c06e86deb2ada14fc4b8b87a55cf"
    );

    let observed = Arc::new(Mutex::new(Vec::new()));
    let service = Service {
        model: EmbeddingModel::new(&gguf::read(&file[..]).unwrap(), file, None).unwrap(),
        digest: digest.clone(),
        observed: observed.clone(),
    };
    let (encoder, listener, uid) = socket("encoder");
    thread::spawn(move || {
        let grants = [(uid, vec!["x:inference.Embedding".into()])].into();
        server::serve_inference(service, listener, None, Some(grants)).unwrap();
    });
    let key = |id| Key::of("site.Entry.v1.state", id);
    let kind = key("a").collection();
    let request = |text: &str| RecallRequest {
        collection: Some(kind.clone().into()),
        field: "body".into(),
        text: text.into(),
        limit: 5,
        filters: vec![],
    };
    let question = "Which IP addresses belong to our research network?";
    let register = "Allocation A17 covers laboratory subnets 10.0.0.0 through 10.255.255.255.";
    let other = "Nightly backups retain seven database snapshots.";
    let background = [
        ("b", other),
        (
            "c",
            "B42 covers remote access clients from 172.16.0.0 through 172.31.255.255.",
        ),
        (
            "d",
            "Interface eth4 obtained its DHCP lease from 192.168.1.1.",
        ),
        ("e", "Gateway 192.168.1.254 carries both branches."),
        ("f", "DNS lookups failed during last night's maintenance."),
    ];
    let spec = |text: &str| Written::sent(format!("body: {text}\nowner: excluded\n").into_bytes());
    let mut restore = None;
    for boot in 0..2 {
        let db = Arc::new(Store::new());
        let writer = db.writer();
        let config = Key::of("inference.Model.v1.configuration", "local");
        let schema = "description: Operations log.\nfields:\n  - name: body\n    type: text\n    description: Observation.\n  - name: owner\n    type: text\n    description: Private author.\n    sensitive: true\n";
        db.claim_described(writer, std::slice::from_ref(&kind), schema)
            .unwrap();
        db.claim_described(
            writer,
            &[config.collection()],
            "description: Local encoder.\n",
        )
        .unwrap();
        let grant = "x:inference.Embedding";
        let connect = |role: &str, rights: Vec<&str>, index: bool| {
            let (path, listener, uid) = socket(role);
            let node = server::Node {
                permissions: Some(
                    [
                        (uid, rights.into_iter().map(String::from).collect()),
                        (uid + 1, vec!["r".into(), grant.into()]),
                    ]
                    .into(),
                ),
                indexing: Some((uid + 1, encoder.clone())),
                restorer: index.then_some(uid),
                ..Default::default()
            };
            let db = db.clone();
            thread::spawn(move || server::serve_with(db, listener, node).unwrap());
            let mut c = Client::connect_once(&path).unwrap();
            fs::remove_file(path).unwrap();
            c.set_timeout(Some(Duration::from_secs(30)));
            c
        };
        let mut owner = connect("state", vec!["r", grant], true);
        if let Some(bytes) = restore.take() {
            owner
                .index_cache(CacheRequest {
                    known: 0,
                    restore: Some(bytes),
                })
                .unwrap();
        }
        let mut denied = connect("denied", vec![grant], false);
        let mut lexical = connect("words", vec!["r:site.Entry"], false);
        let mut peer = connect("agent", vec!["r:site.Entry", grant], false);
        let old = db.create(writer, key("a"), spec(register)).unwrap();
        for (id, body) in background {
            db.create(writer, key(id), spec(body)).unwrap();
        }
        let selection = format!(
            "name: local\nsha256: {digest}\nindex:\n  - site.Entry.v1.state/body\n  - site.Entry.v1.state/owner\n"
        );
        let settings = db
            .create(writer, config, Written::sent(selection.into_bytes()))
            .unwrap();
        let wait_for_save = |c: &mut Client, known: u64| {
            (0..1000)
                .find_map(|_| {
                    let page = c
                        .index_cache(CacheRequest {
                            known,
                            restore: None,
                        })
                        .unwrap();
                    if page.generation != known {
                        Some(page)
                    } else {
                        thread::sleep(Duration::from_millis(20));
                        None
                    }
                })
                .expect("worker published the active selection without a reader")
        };
        let first = wait_for_save(&mut owner, 0);
        let snapshot = first.snapshot;
        assert!(!snapshot.is_empty());
        assert!(!snapshot.windows(5).any(|w| w == b"subne"));
        let (at, data) = store::features::pack(65536, 7, 100, snapshot).unwrap();
        let mut disk = vec![0; 65536];
        disk[at as usize..].copy_from_slice(&data);
        restore = Some(store::features::unpack(&disk, 7, 68, 32).unwrap().to_vec());
        let before = observed.lock().unwrap().len();
        assert!(peer.index_cache(CacheRequest::default()).is_err());
        assert!(denied.recall(request(question)).unwrap().hits.is_empty());
        assert!(lexical.recall(request(question)).unwrap().hits.is_empty());
        let mut masked = request("excluded");
        masked.field = "owner".into();
        assert!(peer.recall(masked).unwrap().hits.is_empty());
        assert_eq!(observed.lock().unwrap().len(), before);
        for c in [&mut owner, &mut peer] {
            let page = c.recall(request(question)).unwrap();
            assert_eq!(page.pending, Some(0));
            assert_eq!(page.hits[0].text, register);
            assert!(page.hits[0].cosine.is_some());
            assert_eq!(page.hits[0].bm25, 0.);
            println!(
                "boot {boot} top result {} cosine {:?}",
                page.hits[0].text, page.hits[0].cosine
            );
        }
        let mut filtered = request(question);
        filtered.filters.push(MatchField {
            field: "body".into(),
            value: other.into(),
        });
        assert_eq!(peer.recall(filtered).unwrap().hits.len(), 1);
        {
            let calls = observed.lock().unwrap();
            assert_eq!(calls.iter().filter(|s| *s == register).count(), 1);
            for (_, body) in background {
                assert_eq!(calls.iter().filter(|s| *s == body).count(), 1);
            }
            assert!(
                !calls
                    .iter()
                    .any(|s| s.contains("excluded") || s == store::sensitive::MASK)
            );
        }
        if boot == 1 {
            // Keep the query, address and permissions fixed. Flip only
            // the range. A stale result would justify the opposite repair.
            let intended =
                "Allocation A17 covers laboratory subnets 1.0.0.0 through 1.255.255.255.";
            let changed = db
                .update(writer, &old.key, old.version, spec(intended))
                .unwrap();
            let second = wait_for_save(&mut owner, first.generation);
            let latest = peer.recall(request(question)).unwrap();
            assert_eq!(latest.hits[0].text, intended);
            assert_eq!(latest.hits[0].version, changed.version);
            assert!(latest.hits.iter().all(|h| h.text != register));
            db.delete(writer, &old.key, changed.version).unwrap();
            let third = wait_for_save(&mut owner, second.generation);
            assert!(third.snapshot.len() < second.snapshot.len());
            assert!(
                peer.recall(request(question))
                    .unwrap()
                    .hits
                    .iter()
                    .all(|h| h.key.as_ref().is_some_and(|k| k.id != "a"))
            );
            db.delete(writer, &settings.key, settings.version).unwrap();
            assert!(
                wait_for_save(&mut owner, third.generation)
                    .snapshot
                    .is_empty()
            );
            assert!(peer.recall(request(question)).unwrap().hits.is_empty());
        }
    }
    fs::remove_file(encoder).unwrap();
}
