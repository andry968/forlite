//! Integration tests for M9: forensics helpers (extension mismatch, encryption
//! detection, interesting-file rules), analyst notes + search/cascade, email
//! artifacts (EML/MBOX), browser artifacts (Chrome/Firefox SQLite + bookmarks
//! JSON), and the M8 overview aggregation. Synthetic fixtures only.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use forcore::db::{Db, KIND_FILE};
use forcore::email;
use forcore::forensics;
use forcore::inspect;
use forcore::overview;
use forcore::triage::{self, TriageOpts};
use forcore::web;
use forcore::ops;
use rusqlite::Connection;

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("forlite_m9_{}_{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn exfat_ts() -> u32 {
    (43 << 25) | (5 << 21) | (1 << 16) | (12 << 11)
}

fn utf16z(s: &str, max_units: usize) -> Vec<u8> {
    let mut v = vec![0u8; max_units * 2];
    for (i, u) in s.encode_utf16().take(max_units).enumerate() {
        v[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
    }
    v
}

/// Build a synthetic exFAT image (1024-byte contiguous clusters, NoFatChain)
/// containing the given root-level files.
fn make_exfat_files(path: &Path, files: &[(&str, &[u8])]) {
    let bps = 512usize;
    let spc = 2usize; // 1024-byte clusters
    let cluster_size = bps * spc;
    let total_sectors = 8192usize; // 4 MiB
    let fat_offset = 24usize;
    let fat_length = 32usize;
    let heap_offset = fat_offset + fat_length;
    let cluster_count = ((total_sectors - heap_offset) * bps / cluster_size) as u32;
    let mut img = vec![0u8; total_sectors * bps];
    {
        let b = &mut img[0..512];
        b[3..11].copy_from_slice(b"EXFAT   ");
        b[72..80].copy_from_slice(&(total_sectors as u64).to_le_bytes());
        b[80..84].copy_from_slice(&(fat_offset as u32).to_le_bytes());
        b[84..88].copy_from_slice(&(fat_length as u32).to_le_bytes());
        b[88..92].copy_from_slice(&(heap_offset as u32).to_le_bytes());
        b[92..96].copy_from_slice(&cluster_count.to_le_bytes());
        b[96..100].copy_from_slice(&2u32.to_le_bytes());
        b[104..106].copy_from_slice(&0x0100u16.to_le_bytes());
        b[108] = 9;
        b[109] = 1; // sectors per cluster = 2
        b[110] = 1;
        b[111] = 0x80;
        b[510] = 0x55;
        b[511] = 0xAA;
    }
    let cluster_off = |c: u32| heap_offset * bps + (c as usize - 2) * cluster_size;
    // FAT: end-of-chain for root directory.
    img[fat_offset * bps + 2 * 4..fat_offset * bps + 2 * 4 + 4]
        .copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());

    // Root directory entries.
    let mut entries: Vec<[u8; 32]> = Vec::new();
    let mut label = [0u8; 32];
    label[0] = 0x83;
    label[1] = 6;
    label[2..2 + 12].copy_from_slice(&utf16z("M9VOL", 6));
    entries.push(label);

    let mut next_cluster = 3u32;
    for (name, data) in files {
        let len = data.len();
        let start = next_cluster;
        let clusters = ((len.max(1) + cluster_size - 1) / cluster_size) as u32;
        let off = cluster_off(start);
        img[off..off + len].copy_from_slice(data);
        next_cluster += clusters;

        let mut e = [0u8; 32];
        e[0] = 0x85; // in use | file
        e[1] = 2; // stream + name secondary entries
        let attrs: u16 = 0x20; // archive
        e[4..6].copy_from_slice(&attrs.to_le_bytes());
        let ts = exfat_ts().to_le_bytes();
        e[8..12].copy_from_slice(&ts);
        e[12..16].copy_from_slice(&ts);
        e[16..20].copy_from_slice(&ts);

        let mut s = [0u8; 32];
        s[0] = 0xC0;
        s[1] = 0x02; // NoFatChain (contiguous)
        s[3] = name.encode_utf16().count() as u8;
        s[20..24].copy_from_slice(&start.to_le_bytes());
        s[24..32].copy_from_slice(&(len as u64).to_le_bytes());

        let mut n = [0u8; 32];
        n[0] = 0xC1;
        let nb = utf16z(name, 15);
        n[2..2 + nb.len()].copy_from_slice(&nb);
        entries.push(e);
        entries.push(s);
        entries.push(n);
    }
    assert!(entries.len() <= cluster_size / 32, "root dir too large");
    let root_off = cluster_off(2);
    for (i, e) in entries.iter().enumerate() {
        img[root_off + i * 32..root_off + (i + 1) * 32].copy_from_slice(e);
    }
    fs::write(path, &img).unwrap();
}

// ---------------- forensics ----------------

fn png_head() -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    v.extend_from_slice(&[0u8; 24]);
    v
}

#[test]
fn m9_forensics_mismatch_encryption_and_rules() {
    // Extension mismatch: PNG bytes named .txt; matching .png is fine; .bin is whitelisted.
    let png = png_head();
    let ti = inspect::detect_type("photo.txt", &png);
    assert_eq!(ti.mime, "image/png");
    let reason = forensics::mismatch("photo.txt", &ti).expect("expected mismatch");
    assert!(reason.contains(".txt"), "reason: {reason}");
    assert!(forensics::mismatch("photo.png", &ti).is_none());
    assert!(forensics::mismatch("photo.bin", &ti).is_none());
    let text = inspect::detect_type("notes.txt", b"hello plain text");
    assert!(forensics::mismatch("notes.txt", &text).is_none());

    // Encryption detection.
    let mut zip_enc = vec![0u8; 32];
    zip_enc[..4].copy_from_slice(b"PK\x03\x04");
    zip_enc[6..8].copy_from_slice(&1u16.to_le_bytes());
    assert!(forensics::detect_encryption("a.zip", &zip_enc).is_some());
    let mut zip_plain = zip_enc.clone();
    zip_plain[6..8].copy_from_slice(&0u16.to_le_bytes());
    assert!(forensics::detect_encryption("a.zip", &zip_plain).is_none());

    let mut pdf = b"%PDF-1.7\n1 0 obj\n<< /Encrypt 5 0 R >>\n".to_vec();
    pdf.extend_from_slice(&[0u8; 16]);
    assert!(forensics::detect_encryption("doc.pdf", &pdf).is_some());
    assert!(forensics::detect_encryption("doc.pdf", b"%PDF-1.4 plain").is_none());

    assert!(forensics::detect_encryption("disk.img", b"LUKS\xba\xbe\x00\x02").is_some());
    let mut vera = vec![0u8; 128];
    vera[64..68].copy_from_slice(b"VERA");
    assert!(forensics::detect_encryption("v.hc", &vera).is_some());
    assert!(forensics::detect_encryption("random.bin", &[0u8; 128]).is_none());

    // Interesting-file rules: builtin + custom JSON file.
    let builtin = forensics::builtin_rules();
    assert!(forensics::interesting_match("wallet.kdbx", "/home/a/wallet.kdbx", &builtin).is_some());
    assert!(forensics::interesting_match(".env", "/app/.env", &builtin).is_some());
    assert!(forensics::interesting_match("photo.jpg", "/home/a/photo.jpg", &builtin).is_none());

    let dir = tmpdir("rules");
    let extra = dir.join("rules.json");
    fs::write(
        &extra,
        r#"[{"id":"my-notes","reason":"interesting:my-notes","extensions":["md"],"names":["CLUE.TXT"],"paths":["/secret/"]}]"#,
    )
    .unwrap();
    let rules = forensics::load_rules(Some(&extra));
    assert!(rules.len() > builtin.len());
    assert_eq!(
        forensics::interesting_match("readme.md", "/x/readme.md", &rules).as_deref(),
        Some("interesting:my-notes")
    );
    assert!(forensics::interesting_match("clue.txt", "/x/clue.txt", &rules).is_some());
    assert!(forensics::interesting_match("a.bin", "/secret/a.bin", &rules).is_some());
    assert!(forensics::interesting_match("a.bin", "/other/a.bin", &rules).is_none());
}

// ---------------- email ----------------

const EML: &[u8] = b"From: Alice <alice@example.com>\r\n\
To: Bob <bob@example.com>\r\n\
Cc: Carol <carol@example.com>\r\n\
Date: Tue, 02 Jan 2024 03:04:05 +0000\r\n\
Subject: Quarterly report\r\n\
Message-ID: <msg-1@example.com>\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"BOUND\"\r\n\
\r\n\
--BOUND\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
Hello Bob, see attached.\r\n\
--BOUND\r\n\
Content-Type: text/plain; name=\"secret.txt\"\r\n\
Content-Disposition: attachment; filename=\"secret.txt\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
aGVsbG8gYXR0YWNobWVudAo=\r\n\
--BOUND--\r\n";

const MBOX: &[u8] = b"From alice@example.com Tue Jan  2 03:04:05 2024\r\n\
From: Alice <alice@example.com>\r\n\
To: Bob <bob@example.com>\r\n\
Subject: First mail\r\n\
\r\n\
Body one.\r\n\
\r\n\
From bob@example.com Tue Jan  2 04:05:06 2024\r\n\
From: Bob <bob@example.com>\r\n\
To: Alice <alice@example.com>\r\n\
Subject: Second mail\r\n\
\r\n\
Body two.\r\n";

#[test]
fn m9_email_parse_eml_mbox() {
    assert!(email::is_email_candidate("inbox.eml"));
    assert!(email::is_email_candidate("archive.mbox"));
    assert!(email::is_email_candidate("Sent"));
    assert!(!email::is_email_candidate("readme.txt"));

    let eml = email::parse_eml(EML);
    assert_eq!(eml.len(), 1);
    let m = &eml[0];
    assert_eq!(m.subject, "Quarterly report");
    assert!(m.from.contains("alice@example.com"));
    assert!(m.to.contains("bob@example.com"));
    assert!(m.cc.contains("carol@example.com"));
    assert_eq!(m.message_id, "<msg-1@example.com>");
    assert!(m.body_text.contains("Hello Bob, see attached."));
    assert_eq!(m.attachments.len(), 1);
    assert_eq!(m.attachments[0].name, "secret.txt");
    assert!(m.attachments[0]
        .preview_text
        .as_deref()
        .unwrap_or("")
        .contains("hello attachment"));
    assert_eq!(m.raw_size, EML.len());

    let mbox = email::parse_mbox(MBOX);
    assert_eq!(mbox.len(), 2, "messages: {:?}", mbox.iter().map(|m| &m.subject).collect::<Vec<_>>());
    assert_eq!(mbox[0].subject, "First mail");
    assert!(mbox[0].body_text.contains("Body one."));
    assert_eq!(mbox[1].subject, "Second mail");
    assert!(mbox[1].body_text.contains("Body two."));

    // parse_email_file dispatches by extension.
    assert_eq!(email::parse_email_file("x.eml", EML).len(), 1);
    assert_eq!(email::parse_email_file("x.mbox", MBOX).len(), 2);
}

// ---------------- browser SQLite fixtures ----------------

fn unix_us(sec: i64) -> i64 {
    sec * 1_000_000
}

fn make_chrome_db(path: &Path) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "CREATE TABLE urls(id INTEGER PRIMARY KEY, url TEXT, title TEXT, visit_count INTEGER, last_visit_time INTEGER);
         CREATE TABLE visits(id INTEGER PRIMARY KEY, url INTEGER, visit_time INTEGER);
         CREATE TABLE downloads(id INTEGER PRIMARY KEY, target_path TEXT, total_bytes INTEGER, received_bytes INTEGER, state INTEGER, start_time INTEGER);
         CREATE TABLE downloads_url_chains(id INTEGER, chain_index INTEGER, url TEXT);
         CREATE TABLE keywords(id INTEGER PRIMARY KEY, short_name TEXT);
         CREATE TABLE keyword_search_terms(keyword_id INTEGER, url_id INTEGER, term TEXT);",
    )
    .unwrap();
    let t_hist = unix_us(1_700_000_000) + web::CHROME_EPOCH_OFFSET * 1_000_000;
    let t_dl = unix_us(1_700_000_100) + web::CHROME_EPOCH_OFFSET * 1_000_000;
    let t_search = unix_us(1_700_000_200) + web::CHROME_EPOCH_OFFSET * 1_000_000;
    conn.execute(
        "INSERT INTO urls(id,url,title,visit_count,last_visit_time) VALUES(1,?1,'Intranet login',3,?2)",
        rusqlite::params!["http://10.0.0.5/login", t_search],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO urls(id,url,title,visit_count,last_visit_time) VALUES(2,?1,'Example site',1,?2)",
        rusqlite::params!["https://example.com/page", t_hist],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO visits(id,url,visit_time) VALUES(1,2,?1)",
        rusqlite::params![t_hist],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO visits(id,url,visit_time) VALUES(2,1,?1)",
        rusqlite::params![t_search],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO keywords(id,short_name) VALUES(1,'Google')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO keyword_search_terms(keyword_id,url_id,term) VALUES(1,1,'forlite secrets')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO downloads(id,target_path,total_bytes,received_bytes,state,start_time) VALUES(1,'/home/user/payload.sh',4096,4096,1,?1)",
        rusqlite::params![t_dl],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO downloads_url_chains(id,chain_index,url) VALUES(1,0,'https://evil.example.net/a/payload.sh')",
        [],
    )
    .unwrap();
    drop(conn);
}

fn make_firefox_db(path: &Path) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "CREATE TABLE moz_places(id INTEGER PRIMARY KEY, url TEXT, title TEXT, visit_count INTEGER, last_visit_date INTEGER);
         CREATE TABLE moz_historyvisits(id INTEGER PRIMARY KEY, place_id INTEGER, visit_date INTEGER);
         CREATE TABLE moz_bookmarks(id INTEGER PRIMARY KEY, type INTEGER, fk INTEGER, parent INTEGER, title TEXT);
         CREATE TABLE moz_annos(id INTEGER PRIMARY KEY, place_id INTEGER, anno_attribute_id INTEGER, content TEXT);
         CREATE TABLE moz_anno_attributes(id INTEGER PRIMARY KEY, name TEXT);",
    )
    .unwrap();
    let t_hist = unix_us(1_700_001_000);
    let t_search = unix_us(1_700_001_500);
    conn.execute(
        "INSERT INTO moz_places(id,url,title,visit_count,last_visit_date) VALUES(1,?1,'Mozilla',2,?2)",
        rusqlite::params!["https://mozilla.org/", t_hist],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO moz_historyvisits(id,place_id,visit_date) VALUES(1,1,?1)",
        rusqlite::params![t_hist],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO moz_places(id,url,title,visit_count,last_visit_date) VALUES(2,?1,'Google Search',1,?2)",
        rusqlite::params!["https://www.google.com/search?q=forlite+rust", t_search],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO moz_bookmarks(id,type,fk,parent,title) VALUES(1,2,0,0,'Bookmarks Menu')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO moz_bookmarks(id,type,fk,parent,title) VALUES(2,1,1,1,'Mozilla Home')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO moz_anno_attributes(id,name) VALUES(1,'downloads/destinationFileURI')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO moz_annos(id,place_id,anno_attribute_id,content) VALUES(1,1,1,?1)",
        rusqlite::params!["file:///home/user/Downloads/report.pdf"],
    )
    .unwrap();
    drop(conn);
}

const CHROME_BOOKMARKS: &[u8] = br#"{
  "roots": {
    "bookmark_bar": {
      "children": [
        {"type": "url", "name": "Example Bookmark", "url": "https://bookmark.example.com/x"}
      ]
    }
  }
}"#;

#[test]
fn m9_web_parse_chrome_firefox_and_scan_case() {
    assert!(web::is_web_candidate("History"));
    assert!(web::is_web_candidate("places.sqlite"));
    assert!(web::is_web_candidate("Bookmarks"));
    assert!(!web::is_web_candidate("history.txt"));
    assert_eq!(web::host_of("https://User@Example.COM:8443/p?q=1"), "example.com");
    assert!(web::is_ip_literal("10.0.0.5"));
    assert_eq!(
        web::url_query_param("https://www.google.com/search?q=forlite+rust", "q").as_deref(),
        Some("forlite rust")
    );

    let dir = tmpdir("web");
    let chrome_path = dir.join("History");
    let firefox_path = dir.join("places.sqlite");
    make_chrome_db(&chrome_path);
    make_firefox_db(&firefox_path);

    let img_path = dir.join("browser.img");
    make_exfat_files(
        &img_path,
        &[
            ("History", &fs::read(&chrome_path).unwrap()),
            ("places.sqlite", &fs::read(&firefox_path).unwrap()),
            ("Bookmarks", CHROME_BOOKMARKS),
            ("not-a-db.sqlite", b"plain text file"),
        ],
    );
    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let summary = ops::add_source(&mut db, &img_path, &case).unwrap();
    let scan = web::scan_case(&db, &HashMap::new()).unwrap();
    assert!(scan.files_scanned >= 3, "files_scanned={}", scan.files_scanned);

    // Chrome history + Firefox history.
    assert_eq!(scan.history.len(), 3, "history: {:?}", scan.history);
    let chrome_hit = scan
        .history
        .iter()
        .find(|h| h.url.contains("10.0.0.5/login"))
        .expect("chrome history row");
    assert!(chrome_hit.ip_literal);
    assert_eq!(chrome_hit.host, "10.0.0.5");
    assert_eq!(chrome_hit.visit_count, 3);
    assert_eq!(chrome_hit.source_id, summary.source_id);
    assert!(scan.history.iter().any(|h| h.url.contains("mozilla.org")));
    assert!(scan
        .history
        .iter()
        .any(|h| h.url.contains("example.com/page")));

    // Chrome download + Firefox moz_annos download record.
    assert_eq!(scan.downloads.len(), 2, "downloads: {:?}", scan.downloads);
    let dl = scan
        .downloads
        .iter()
        .find(|d| d.url == "https://evil.example.net/a/payload.sh")
        .expect("chrome download");
    assert_eq!(dl.target_path, "/home/user/payload.sh");
    assert_eq!(dl.state, "complete");
    assert_eq!(dl.total_bytes, 4096);
    assert!(dl.time > 1_700_000_000);
    let ffdl = scan
        .downloads
        .iter()
        .find(|d| d.path == "/places.sqlite")
        .expect("firefox download");
    assert_eq!(ffdl.target_path, "/home/user/Downloads/report.pdf");

    // Search queries from Chrome keyword_search_terms and Firefox Google URL.
    assert!(scan
        .search
        .iter()
        .any(|s| s.query == "forlite secrets" && s.engine == "Google"));
    assert!(scan
        .search
        .iter()
        .any(|s| s.query == "forlite rust" && s.engine.contains("google")));

    // Bookmarks from Chrome JSON and Firefox moz_bookmarks.
    assert!(scan
        .bookmarks
        .iter()
        .any(|b| b.title == "Example Bookmark" && b.url == "https://bookmark.example.com/x"));
    assert!(scan
        .bookmarks
        .iter()
        .any(|b| b.title == "Mozilla Home" && b.url == "https://mozilla.org/"));
}

#[test]
fn m9_email_scan_case_from_image() {
    let dir = tmpdir("email");
    let img_path = dir.join("mail.img");
    make_exfat_files(&img_path, &[("inbox.eml", EML), ("archive.mbox", MBOX), ("readme.txt", b"not mail")]);
    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let summary = ops::add_source(&mut db, &img_path, &case).unwrap();
    let scan = email::scan_case(&db, &HashMap::new()).unwrap();
    assert_eq!(scan.files_scanned, 2, "notes: {:?}", scan.notes);
    assert_eq!(scan.messages.len(), 3, "messages: {:?}", scan.messages);
    let subjects: Vec<&str> = scan.messages.iter().map(|m| m.subject.as_str()).collect();
    assert!(subjects.contains(&"Quarterly report"));
    assert!(subjects.contains(&"First mail"));
    assert!(subjects.contains(&"Second mail"));
    let rep = scan
        .messages
        .iter()
        .find(|m| m.subject == "Quarterly report")
        .unwrap();
    assert_eq!(rep.source_id, summary.source_id);
    assert!(rep.path.ends_with("inbox.eml"));
    assert_eq!(rep.attachments, vec!["secret.txt".to_string()]);
    assert!(scan.notes.is_empty(), "notes: {:?}", scan.notes);
}

// ---------------- notes + overview ----------------

#[test]
fn m9_notes_crud_search_cascade_and_artifact_cache() {
    let dir = tmpdir("notes");
    let img_path = dir.join("disk.img");
    make_exfat_files(
        &img_path,
        &[("hello.txt", b"hello world\n"), ("secret.txt", b"top secret\n")],
    );
    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    ops::add_source(&mut db, &img_path, &case).unwrap();
    let vol = db.volumes(1).unwrap().remove(0);
    let hello = db.find_path(vol.id, "/hello.txt").unwrap().unwrap();
    assert_eq!(hello.kind, KIND_FILE);

    let n1 = db.add_note(hello.id, "First observation on hello").unwrap();
    let n2 = db.add_note(hello.id, "Second note about the SECRET token").unwrap();
    assert_eq!(db.notes_for_node(hello.id).unwrap().len(), 2);
    assert_eq!(db.all_notes().unwrap().len(), 2);

    // Search matches body and path, case-insensitive.
    let by_body = db.search_notes("secret token", 10).unwrap();
    assert_eq!(by_body.len(), 1);
    assert_eq!(by_body[0].id, n2);
    let by_path = db.search_notes("hello.txt", 10).unwrap();
    assert_eq!(by_path.len(), 2);
    assert!(db.search_notes("no-such-needle", 10).unwrap().is_empty());

    assert!(db.update_note(n1, "Updated observation").unwrap());
    let upd = db.notes_for_node(hello.id).unwrap();
    assert!(upd.iter().any(|n| n.id == n1 && n.body == "Updated observation"));
    assert!(db.delete_note(n2).unwrap() > 0);
    assert_eq!(db.all_notes().unwrap().len(), 1);

    // Artifact cache + signature invalidation.
    let sig = db.artifact_sig().unwrap();
    assert!(db.artifact_get("email", &sig).unwrap().is_none());
    db.artifact_put("email", &sig, "{\"messages\":[]}").unwrap();
    assert_eq!(
        db.artifact_get("email", &sig).unwrap().as_deref(),
        Some("{\"messages\":[]}")
    );
    db.artifact_clear().unwrap();
    assert!(db.artifact_get("email", &sig).unwrap().is_none());

    // Clearing volume nodes cascades to notes and changes the signature.
    db.clear_volume_nodes(vol.id).unwrap();
    assert!(db.all_notes().unwrap().is_empty());
    assert_ne!(db.artifact_sig().unwrap(), sig);
}

#[test]
fn m9_overview_and_triage_forensics_counts() {
    let dir = tmpdir("overview");
    let img_path = dir.join("mix.img");
    let file_txt = b"plain text flag{overview_test}";
    let zip_enc = {
        let mut v = vec![0u8; 32];
        v[..4].copy_from_slice(b"PK\x03\x04");
        v[6..8].copy_from_slice(&1u16.to_le_bytes());
        v
    };
    make_exfat_files(
        &img_path,
        &[
            ("hello.txt", file_txt),
            ("photo.txt", &png_head()),
            ("secret.zip", &zip_enc),
            ("wallet.kdbx", b"kdbx random bytes"),
        ],
    );
    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let summary = ops::add_source(&mut db, &img_path, &case).unwrap();
    let vol = db.volumes(summary.source_id).unwrap().remove(0);
    let hello = db.find_path(vol.id, "/hello.txt").unwrap().unwrap();
    let photo = db.find_path(vol.id, "/photo.txt").unwrap().unwrap();
    db.add_tag(hello.id, "evidence").unwrap();
    db.add_tag(photo.id, "mismatch").unwrap();
    db.add_note(hello.id, "Analyst note for overview").unwrap();

    // Before triage.
    let ov0 = overview::build(&db, None).unwrap();
    assert_eq!(ov0.sources, 1);
    assert_eq!(ov0.volumes, 1);
    assert!(ov0.files >= 4);
    assert_eq!(ov0.tag_count, 2);
    assert_eq!(ov0.note_count, 1);
    assert!(!ov0.triage.ran);
    assert!(ov0.extensions.iter().any(|e| e.name == "txt"));
    assert_eq!(ov0.tags_by_label.len(), 2);
    assert_eq!(ov0.notes.len(), 1);
    assert!(ov0.timeline_min.is_some() && ov0.timeline_max.is_some());
    assert!(!ov0.histogram.is_empty());

    // Triage with default rules finds mismatch, encryption, interesting file.
    let rep = triage::run(
        &db,
        &TriageOpts {
            quick: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(rep.mismatch.iter().any(|m| m.path == "/photo.txt"), "mismatch: {:?}", rep.mismatch);
    assert!(
        rep.encrypted.iter().any(|e| e.path == "/secret.zip"),
        "encrypted: {:?}",
        rep.encrypted
    );
    assert!(
        rep.interesting.iter().any(|i| i.path == "/wallet.kdbx"),
        "interesting: {:?}",
        rep.interesting
    );

    let ov = overview::build(&db, Some(&rep)).unwrap();
    assert!(ov.triage.ran);
    assert_eq!(ov.triage.mismatch, rep.mismatch.len());
    assert_eq!(ov.triage.encrypted, rep.encrypted.len());
    assert_eq!(ov.triage.interesting, rep.interesting.len());
    assert_eq!(ov.triage.flags, rep.flags.len());
    assert!(ov.triage_report.is_some());
    assert_eq!(ov.per_volume.len(), 1);
    assert_eq!(ov.per_volume[0].volume_id, vol.id);
    assert!(ov.top_largest.iter().any(|f| f.name == "hello.txt"));
}

#[test]
fn m9_artifacts_cache_hit_paths() {
    // artifact cache is keyed by kind+sig; verify separate kinds don't collide.
    let dir = tmpdir("cache");
    let case = dir.join("case.db");
    let db = Db::open(&case).unwrap();
    let sig = db.artifact_sig().unwrap();
    db.artifact_put("email", &sig, "E").unwrap();
    db.artifact_put("web", &sig, "W").unwrap();
    assert_eq!(db.artifact_get("email", &sig).unwrap().as_deref(), Some("E"));
    assert_eq!(db.artifact_get("web", &sig).unwrap().as_deref(), Some("W"));
    db.artifact_put("email", &sig, "E2").unwrap();
    assert_eq!(db.artifact_get("email", &sig).unwrap().as_deref(), Some("E2"));
}

#[test]
fn m9_web_wal_sidecar_recovered_from_temp_copy() {
    let dir = tmpdir("webwal");
    let db_path = dir.join("History");
    let conn = Connection::open(&db_path).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.pragma_update(None, "wal_autocheckpoint", "0").unwrap();
    conn.execute_batch(
        "CREATE TABLE urls(id INTEGER PRIMARY KEY, url TEXT, title TEXT, visit_count INTEGER, last_visit_time INTEGER);
         INSERT INTO urls VALUES(1,'https://wal.example.org/secret','WAL site',1,13350000000000000);",
    )
    .unwrap();
    // Snapshot the DB + sidecars while the writer is still open so the row
    // lives only in the WAL, not in the main file.
    let main = fs::read(&db_path).unwrap();
    let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
    let shm_path = PathBuf::from(format!("{}-shm", db_path.display()));
    let wal = fs::read(&wal_path).unwrap();
    let shm = fs::read(&shm_path).unwrap();
    drop(conn);
    assert!(!wal.is_empty(), "WAL should contain the uncheckpointed row");

    let img_path = dir.join("wal.img");
    make_exfat_files(
        &img_path,
        &[
            ("History", &main),
            ("History-wal", &wal),
            ("History-shm", &shm),
        ],
    );
    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    ops::add_source(&mut db, &img_path, &case).unwrap();
    let scan = web::scan_case(&db, &HashMap::new()).unwrap();
    assert_eq!(scan.files_scanned, 1, "notes: {:?}", scan.notes);
    assert!(
        scan.history
            .iter()
            .any(|h| h.url == "https://wal.example.org/secret" && h.host == "wal.example.org"),
        "history: {:?}, notes: {:?}",
        scan.history,
        scan.notes
    );
}

#[test]
fn m9_remove_source_only_clears_case_data() {
    let dir = tmpdir("rmsrc");
    let img_path = dir.join("disk.img");
    make_exfat_files(
        &img_path,
        &[("hello.txt", b"hello world\n"), ("secret.txt", b"top secret\n")],
    );
    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let s1 = ops::add_source(&mut db, &img_path, &case).unwrap();
    let s2 = ops::add_source(&mut db, &img_path, &case).unwrap();
    let vol1 = db.volumes(s1.source_id).unwrap().remove(0);
    let vol2 = db.volumes(s2.source_id).unwrap().remove(0);
    let n1 = db.find_path(vol1.id, "/hello.txt").unwrap().unwrap();
    let n2 = db.find_path(vol2.id, "/hello.txt").unwrap().unwrap();
    db.add_tag(n1.id, "first-source").unwrap();
    db.add_note(n1.id, "note on first source").unwrap();
    db.add_tag(n2.id, "second-source").unwrap();
    db.add_note(n2.id, "note on second source").unwrap();
    let sig = db.artifact_sig().unwrap();
    db.artifact_put("email", &sig, "{\"messages\":[]}").unwrap();

    let removed = ops::remove_source(&db, &case, s1.source_id).unwrap();
    assert_eq!(removed.source_id, s1.source_id);
    assert_eq!(removed.volumes, vec![vol1.id]);
    assert!(db.source_by_id(s1.source_id).unwrap().is_none());
    assert!(db.volume_by_id(vol1.id).unwrap().is_none());
    assert!(db.node_by_id(n1.id).unwrap().is_none());
    assert!(db.all_tags().unwrap().iter().all(|t| t.source_id == s2.source_id));
    assert!(db.all_notes().unwrap().iter().all(|n| n.source_id == s2.source_id));
    assert!(db.artifact_get("email", &sig).unwrap().is_none());
    // FTS row for the deleted node is gone too.
    let fts_left: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM node_fts WHERE rowid=?1",
            rusqlite::params![n1.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fts_left, 0);

    // Other source remains intact, and the original evidence file is untouched.
    assert!(db.source_by_id(s2.source_id).unwrap().is_some());
    assert!(db.volume_by_id(vol2.id).unwrap().is_some());
    assert!(db.node_by_id(n2.id).unwrap().is_some());
    assert!(db.find_path(vol2.id, "/secret.txt").unwrap().is_some());
    assert!(img_path.is_file());
    assert!(ops::remove_source(&db, &case, 9999).is_err());
}

#[test]
fn m9_overview_histogram_uses_activity_buckets_and_stops_at_last_activity() {
    let dir = tmpdir("hist");
    let img_path = dir.join("disk.img");
    make_exfat_files(
        &img_path,
        &[
            ("a.txt", b"a"),
            ("b.txt", b"b"),
            ("c.txt", b"c"),
        ],
    );
    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    ops::add_source(&mut db, &img_path, &case).unwrap();

    let lo = 1_700_000_000i64;
    let mid = lo + 2 * 3600;
    let hi = lo + 5 * 3600 + 1200;
    for (name, ts) in [("a.txt", lo), ("b.txt", mid), ("c.txt", hi)] {
        db.conn
            .execute(
                "UPDATE node SET mtime=?1 WHERE name=?2 AND kind=1",
                rusqlite::params![ts, name],
            )
            .unwrap();
    }
    let ov = overview::build(&db, None).unwrap();
    assert_eq!(ov.timeline_min, Some(lo));
    assert_eq!(ov.timeline_max, Some(hi));
    assert_eq!(ov.histogram.len(), 3, "empty gap buckets should be skipped");
    assert_eq!(ov.histogram[0].start, lo);
    assert_eq!(ov.histogram[1].start, mid);
    assert_eq!(ov.histogram.last().unwrap().end, hi, "last bucket stops at last activity");
    assert!(ov.histogram.iter().all(|b| b.end > b.start));
    assert_eq!(
        ov.histogram.iter().map(|b| b.allocated).sum::<i64>(),
        ov.files
    );
}

#[test]
fn m9_overview_source_filter_scopes_all_stats() {
    let dir = tmpdir("ovfilter");
    let img1 = dir.join("one.img");
    let img2 = dir.join("two.img");
    make_exfat_files(
        &img1,
        &[("alpha.txt", b"aaa"), ("beta.log", b"bbbb")],
    );
    make_exfat_files(
        &img2,
        &[("gamma.txt", b"ccccc"), ("delta.bin", b"dddddd"), ("eps.bin", b"e")],
    );
    let case = dir.join("case.db");
    let mut db = Db::open(&case).unwrap();
    let s1 = ops::add_source(&mut db, &img1, &case).unwrap();
    let s2 = ops::add_source(&mut db, &img2, &case).unwrap();

    let lo = 1_700_000_000i64;
    let hi1 = lo + 4000;
    let t2 = lo + 7200;
    let hi2 = lo + 10 * 3600 + 1200;
    let set = |db: &Db, pid: i64, name: &str, ts: i64| {
        let vol = db.volume_by_id(pid).unwrap().unwrap();
        let node = db.find_path(vol.id, &format!("/{name}")).unwrap().unwrap();
        db.conn
            .execute("UPDATE node SET mtime=?1 WHERE id=?2", rusqlite::params![ts, node.id])
            .unwrap();
    };
    let vol_s1 = db.volumes(s1.source_id).unwrap().remove(0);
    let vol_s2 = db.volumes(s2.source_id).unwrap().remove(0);
    set(&db, vol_s1.id, "alpha.txt", lo);
    set(&db, vol_s1.id, "beta.log", hi1);
    set(&db, vol_s2.id, "gamma.txt", t2);
    set(&db, vol_s2.id, "delta.bin", t2 + 3600);
    set(&db, vol_s2.id, "eps.bin", hi2);
    let alpha = db.find_path(vol_s1.id, "/alpha.txt").unwrap().unwrap();
    db.add_tag(alpha.id, "src1-tag").unwrap();
    db.add_note(alpha.id, "src1 note").unwrap();

    let all = overview::build(&db, None).unwrap();
    assert_eq!(all.sources, 2);
    assert_eq!(all.files, 5);
    assert_eq!(all.volumes, 2);

    let only1 = overview::build_for_source(&db, None, Some(s1.source_id)).unwrap();
    assert_eq!(only1.sources, 1);
    assert_eq!(only1.volumes, 1);
    assert_eq!(only1.files, 2);
    assert_eq!(only1.entries, db.stats(vol_s1.id).unwrap().total);
    assert!(all.entries > only1.entries);
    assert_eq!(only1.per_volume.len(), 1);
    assert_eq!(only1.per_volume[0].source_id, s1.source_id);
    assert_eq!(only1.timeline_min, Some(lo));
    assert_eq!(only1.timeline_max, Some(hi1));
    assert_eq!(only1.histogram.len(), 2);
    assert_eq!(only1.histogram.last().unwrap().end, hi1);
    assert_eq!(
        only1.histogram.iter().map(|b| b.allocated).sum::<i64>(),
        only1.files
    );
    let only1_exts: Vec<(String, i64)> = only1
        .extensions
        .iter()
        .map(|e| (e.name.clone(), e.count))
        .collect();
    assert!(only1_exts.contains(&("txt".to_string(), 1)));
    assert!(only1_exts.contains(&("log".to_string(), 1)));
    assert!(only1.top_largest.iter().all(|f| f.source_id == s1.source_id));
    assert!(only1.recent.iter().all(|f| f.source_id == s1.source_id));
    assert_eq!(only1.tag_count, 1);
    assert_eq!(only1.note_count, 1);
    assert_eq!(
        only1.sizes.iter().map(|b| b.count).sum::<i64>(),
        only1.files
    );

    let only2 = overview::build_for_source(&db, None, Some(s2.source_id)).unwrap();
    assert_eq!(only2.sources, 1);
    assert_eq!(only2.files, 3);
    assert_eq!(only2.tag_count, 0);
    assert_eq!(only2.note_count, 0);
    let only2_exts: Vec<(String, i64)> = only2
        .extensions
        .iter()
        .map(|e| (e.name.clone(), e.count))
        .collect();
    assert!(only2_exts.contains(&("bin".to_string(), 2)));
    assert!(only2_exts.contains(&("txt".to_string(), 1)));
    assert!(overview::build_for_source(&db, None, Some(99999)).is_err());
}
