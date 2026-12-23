// SPDX-License-Identifier: MPL-2.0
use ouro::client::{
    ScopedAddress,
    archive::{Archive, Entry},
};
use ouro_mcp::json::{Json, parse, quote};
use ouro_mcp::text;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::DirBuilderExt,
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
};

struct Client(Child, BufReader<ChildStdout>);

impl Drop for Client {
    fn drop(&mut self) {
        self.0.stdin.take();
        let _ = self.0.wait();
    }
}

impl Client {
    fn start(dir: &Path, source: &str) -> Self {
        let built = env!("CARGO_BIN_EXE_ouro-mcp");
        let mut child = Command::new(built)
            .arg("--archive")
            .arg(dir)
            .arg(source)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        let mut c = Self(child, reader);
        assert!(c.rpc("tools/list", "{}").get("error").is_some());
        let response=c.rpc(
            "initialize",
            r#"{"protocolVersion":"2025-11-25","clientInfo":{"name":"reader","version":"1"},"capabilities":{}}"#,
        );
        assert_eq!(
            text(response.get("result").unwrap(), "protocolVersion"),
            Some("2025-11-25")
        );
        assert!(c.rpc("tools/list", "{}").get("error").is_some());
        c.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        let response = c.rpc("tools/list", "{}");
        let tools = response
            .get("result")
            .unwrap()
            .get("tools")
            .unwrap()
            .items();
        assert_eq!(tools.len(), 4);
        for tool in tools {
            assert_eq!(
                tool.get("annotations").unwrap().get("readOnlyHint"),
                Some(&Json::Bool(true))
            );
        }
        c
    }
    fn send(&mut self, s: &str) {
        let w = self.0.stdin.as_mut().unwrap();
        writeln!(w, "{s}").unwrap();
        w.flush().unwrap();
    }
    fn receive(&mut self) -> Json {
        let mut line = String::new();
        self.1.read_line(&mut line).unwrap();
        parse(&line).unwrap()
    }
    fn rpc(&mut self, method: &str, params: &str) -> Json {
        self.send(&format!(
            r#"{{"jsonrpc":"2.0","id":"call","method":{},"params":{params}}}"#,
            quote(method)
        ));
        let j = self.receive();
        assert_eq!(text(&j, "id"), Some("call"));
        j
    }
    fn tool(&mut self, name: &str, args: &str) -> Json {
        let j = self.rpc(
            "tools/call",
            &format!(r#"{{"name":{},"arguments":{args}}}"#, quote(name)),
        );
        let item = &j.get("result").unwrap().get("content").unwrap().items()[0];
        parse(text(item, "text").unwrap()).unwrap()
    }
    fn fetch(&mut self, loc: &Json, field: &str, offset: usize) -> Json {
        self.tool(
            "read_record",
            &format!(
                r#"{{"kind":{},"id":{},"field":{},"offset":{offset}}}"#,
                loc.get("kind").unwrap(),
                loc.get("id").unwrap(),
                quote(field)
            ),
        )
    }
}

#[test]
fn unrelated_collection_is_read_only_and_pages_are_lossless() {
    let dir = std::env::temp_dir().join(format!("source-mcp-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let body = format!("{}🌱\n\"seeds\"", "a".repeat(8191));
    let row = Entry {
        key: ScopedAddress::of("garden.Note.v1.state", "plot"),
        fields: [("caption".to_owned(), body.clone())].into(),
    };
    Archive::new("field", vec![row])
        .unwrap()
        .publish(&dir)
        .unwrap();
    let path = dir.join("records");
    let bytes = fs::read(&path).unwrap();
    let mut c = Client::start(&dir, "field");
    let types = c.tool("list_types", "{}");
    assert_eq!(
        text(&types.get("types").unwrap().items()[0], "kind"),
        Some("garden.Note.v1.state")
    );
    let recall = c.tool("recall", r#"{"text":"seeds","field":"caption"}"#);
    let passage = &recall.get("hits").unwrap().items()[0];
    assert_eq!(text(passage, "id"), Some("plot"));
    assert!(text(passage, "text").unwrap().contains("seeds"));
    let page = c.tool("search_records", r#"{"text":"🌱","field":"caption"}"#);
    let hit = &page.get("hits").unwrap().items()[0];
    let a = c.fetch(hit, "caption", 0);
    assert_eq!(a.get("next"), Some(&Json::Number("8191".into())));
    let b = c.fetch(hit, "caption", 8191);
    assert_eq!(
        format!("{}{}", text(&a, "text").unwrap(), text(&b, "text").unwrap()),
        body
    );
    assert_eq!(b.get("next"), Some(&Json::Null));
    for args in [
        r#"{"name":"import","arguments":{}}"#,
        r#"{"name":"recall","arguments":{"text":"a","node":"other"}}"#,
        r#"{"name":"recall","arguments":{"text":"a","where":{"role":false}}}"#,
        r#"{"name":"list_types","arguments":{"limit":0}}"#,
        r#"{"name":"list_records","arguments":{}}"#,
        r#"{"name":"search_records","arguments":{"path":"private"}}"#,
        r#"{"name":"search_records","arguments":{"limit":13}}"#,
        r#"{"name":"search_records","arguments":{"text":"a","text":"b"}}"#,
        r#"{"name":"read_record","arguments":{"kind":"garden.Note.v1.state","id":"plot","field":"caption","offset":8192}}"#,
    ] {
        c.send(&format!(
            r#"{{"jsonrpc":"2.0","method":"tools/call","id":1,"params":{args}}}"#
        ));
        assert!(c.receive().get("error").is_some());
    }
    assert!(c.rpc("resources/read", "{}").get("error").is_some());
    drop(c);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
#[cfg(feature = "workload")]
#[ignore = "explicit local input only"]
fn explicit_local_archive_survives_a_fresh_process() {
    use std::env;
    let input = env::var("RECALL_DIRECTORY").unwrap();
    let dir = Path::new(&input);
    let source = env::var("RECALL_SOURCE").unwrap();
    let phrase = env::var("RECALL_LITERAL").unwrap();
    let bytes = fs::read(dir.join("records")).unwrap();
    let mut a = Client::start(dir, &source);
    let args = format!(
        r#"{{"field":"text","text":{},"where":{{"role":"user"}},"limit":1}}"#,
        quote(&phrase)
    );
    let page = a.tool("search_records", &args);
    let hit = page
        .get("hits")
        .unwrap()
        .items()
        .first()
        .expect("expected a disclosed user passage");
    let found = hit.get("offset").unwrap().to_string().parse().unwrap();
    let first = a.fetch(hit, "text", found);
    assert!(text(&first, "text").unwrap().contains(&phrase));
    let neighbor = first.get("following").unwrap();
    assert_ne!(neighbor, &Json::Null);
    let reply = a.fetch(neighbor, "text", 0);
    assert_eq!(reply.get("previous").unwrap().get("id"), hit.get("id"));
    drop(a);
    let mut b = Client::start(dir, &source);
    assert!(b.tool("search_records", &args) == page);
    assert!(b.fetch(hit, "text", found) == first);
    // Walk every published text field via the wire protocol, comparing the
    // result against the original disclosed row without logging the body.
    let archive = Archive::decode(&source, &bytes).unwrap();
    let reader = archive.reader(|_| true);
    assert!(archive.encode() == bytes);
    let ranked = b.tool("recall", &args);
    let passages = ranked.get("hits").unwrap().items();
    assert!(!passages.is_empty());
    for passage in passages {
        let kind = text(passage, "kind").unwrap();
        let key = ScopedAddress::new(
            ouro::foundation::record::names::namespace(kind),
            kind,
            text(passage, "id").unwrap(),
        );
        let row = reader.get(&key).unwrap();
        let offset = |k| {
            passage
                .get(k)
                .unwrap()
                .to_string()
                .parse::<usize>()
                .unwrap()
        };
        assert!(row.fields["role"] == "user");
        assert!(text(passage, "text") == row.fields["text"].get(offset("start")..offset("end")));
    }
    let mut expected = reader.entries();
    let mut count = 0;
    let mut previous = None;
    let mut last_next = None;
    let mut pieces = 0;
    loop {
        let page = b.tool(
            "search_records",
            &format!(r#"{{"field":"text","newest":false,"skip":{count},"limit":12}}"#),
        );
        for hit in page.get("hits").unwrap().items() {
            let kind = text(hit, "kind").unwrap();
            let key = ScopedAddress::new(
                ouro::foundation::record::names::namespace(kind),
                kind,
                text(hit, "id").unwrap(),
            );
            let row = expected.next().expect("more results than archived records");
            assert!(row.key == key);
            let mut body = String::new();
            let mut at = 0;
            loop {
                let part = b.fetch(hit, "text", at);
                pieces += 1;
                assert_eq!(text(&part, "source"), Some(source.as_str()));
                if at == 0 {
                    assert_eq!(
                        part.get("previous").and_then(|v| text(v, "id")),
                        previous.as_deref()
                    );
                    if count != 0 {
                        assert_eq!(last_next.as_deref(), Some(key.id.as_str()));
                    }
                    last_next = part
                        .get("following")
                        .and_then(|v| text(v, "id"))
                        .map(str::to_owned);
                }
                body.push_str(text(&part, "text").unwrap());
                match part.get("next").unwrap() {
                    Json::Null => break,
                    Json::Number(n) => {
                        let next = n.parse().unwrap();
                        assert!(next > at && next == body.len());
                        at = next;
                    }
                    _ => panic!("invalid continuation"),
                }
            }
            assert!(row.fields["text"] == body);
            previous = Some(key.id);
            count += 1;
        }
        if page.get("next") == Some(&Json::Null) {
            break;
        }
        assert_eq!(page.get("next"), Some(&Json::Number(count.to_string())));
    }
    assert!(last_next.is_none());
    assert!(count > 0 && expected.next().is_none());
    assert!(fs::read(dir.join("records")).unwrap() == bytes);
    println!(
        "verified {count} records in {pieces} pieces, source, literal, adjacency, restart and unchanged archive"
    );
}
