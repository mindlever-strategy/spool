//! Tests for search by meaning: passages, ranking, storage, and the MCP tools that use them.
//! They run against a fake model that knows a few groups of synonyms (see `fake.rs`).

use super::fake::{vector_of, FakeEmbedder};
use super::{chunk, rank, store, TextEmbedder, DIM};
use crate::config::McpAccess;
use crate::db::{self, Scope};
use crate::mcp::tests::TestHost;
use crate::mcp::tools;
use serde_json::{json, Value};
use std::sync::Arc;

fn call(host: &TestHost, name: &str, args: Value) -> tools::Outcome {
    tools::call(host, "Claude Code", name, &args)
}

fn id_in(text: &str) -> i64 {
    let start = text.find('[').unwrap() + 1;
    let end = text[start..].find(']').unwrap() + start;
    text[start..end].parse().unwrap()
}

fn save(host: &TestHost, text: &str) -> i64 {
    let r = call(host, "save_memory", json!({"text": text}));
    assert!(!r.is_error, "{}", r.text);
    id_in(&r.text)
}

fn fake() -> Arc<dyn TextEmbedder> {
    Arc::new(FakeEmbedder::default())
}

// ---------------- Passages ----------------

fn item_with(host: &TestHost, text: &str, title: &str) -> db::Item {
    let id = save(host, text);
    if !title.is_empty() {
        let c = host.conn.lock().unwrap();
        db::update_item(&c, id, &db::ItemPatch { title: Some(title.into()), ..Default::default() }).unwrap();
    }
    let c = host.conn.lock().unwrap();
    db::get_item(&c, id).unwrap().unwrap()
}

#[test]
fn a_short_note_is_one_passage_that_starts_with_its_title() {
    let host = TestHost::new(McpAccess::ReadWrite);
    let it = item_with(&host, "Pro costs 399 rupees a month", "Pricing");
    let p = chunk::chunks(&it);
    assert_eq!(p.len(), 1);
    assert!(p[0].starts_with("Pricing "), "{}", p[0]);
    assert!(p[0].contains("399 rupees"));
}

#[test]
fn the_passage_of_an_unsaved_note_is_the_first_passage_it_will_have_once_saved() {
    let host = TestHost::new(McpAccess::ReadWrite);
    let it = item_with(&host, "Pro costs 399 rupees a month", "Pricing");
    let mut tagged = it.clone();
    tagged.note = "checked with Asha".into();
    tagged.tags = "pricing, plans".into();
    assert_eq!(
        chunk::passage_of("Pricing", "checked with Asha", "pricing, plans", "Pro costs 399 rupees a month"),
        chunk::chunks(&tagged)[0]
    );
    let long: Vec<String> = (0..400).map(|i| format!("w{i}")).collect();
    tagged.content = long.join(" ");
    assert_eq!(
        chunk::passage_of("Pricing", "checked with Asha", "pricing, plans", &tagged.content),
        chunk::chunks(&tagged)[0]
    );
}

#[test]
fn a_long_note_is_cut_into_passages_and_capped() {
    let host = TestHost::new(McpAccess::ReadWrite);
    let words: Vec<String> = (0..600).map(|i| format!("w{i}")).collect();
    let it = item_with(&host, &words.join(" "), "");
    let p = chunk::chunks(&it);
    assert!(p.len() > 2 && p.len() <= chunk::MAX_CHUNKS, "{}", p.len());
    assert!(p.iter().all(|s| s.split_whitespace().count() <= chunk::WORDS_PER_CHUNK + 40));
    // Every word survives, in order, when the note is under the cap.
    assert_eq!(p.join(" ").split_whitespace().count(), 600);

    let huge: Vec<String> = (0..20_000).map(|i| format!("x{i}")).collect();
    let mut it2 = it.clone();
    it2.content = huge.join(" ");
    assert_eq!(chunk::chunks(&it2).len(), chunk::MAX_CHUNKS);
}

#[test]
fn a_note_without_text_has_no_passages() {
    let host = TestHost::new(McpAccess::ReadWrite);
    let mut it = item_with(&host, "something", "");
    it.content = "   ".into();
    it.title.clear();
    it.summary.clear();
    it.note.clear();
    it.tags.clear();
    assert!(chunk::chunks(&it).is_empty());
}

// ---------------- Ranking arithmetic ----------------

#[test]
fn normalize_makes_unit_vectors_and_leaves_zero_alone() {
    let mut v = vec![3.0, 4.0];
    rank::normalize(&mut v);
    assert!((rank::dot(&v, &v) - 1.0).abs() < 1e-6);
    let mut z = vec![0.0; 4];
    rank::normalize(&mut z);
    assert_eq!(z, vec![0.0; 4]);
}

#[test]
fn blobs_roundtrip_and_reject_the_wrong_length() {
    let v = vec![0.25f32, -1.5, 3.0];
    let b = rank::to_blob(&v);
    assert_eq!(rank::from_blob(&b, 3), Some(v));
    assert_eq!(rank::from_blob(&b, 4), None);
    assert_eq!(rank::from_blob(&b[..11], 3), None);
}

#[test]
fn fusion_prefers_what_both_lists_agree_on() {
    let fused = rank::fuse(&[vec![1, 2, 3], vec![9, 3, 8]], 60.0);
    assert_eq!(fused[0], 3, "{fused:?}");
    assert_eq!(fused.len(), 5);
}

#[test]
fn fusion_keeps_first_seen_order_on_ties_and_handles_empty_lists() {
    assert_eq!(rank::fuse(&[vec![5, 6], vec![]], 60.0), vec![5, 6]);
    assert!(rank::fuse(&[], 60.0).is_empty());
    // 1 and 2 swap places in the two lists, so they tie: the one seen first stays first.
    assert_eq!(rank::fuse(&[vec![1, 2], vec![2, 1]], 60.0), vec![1, 2]);
}

#[test]
fn the_fake_model_puts_synonyms_close_and_strangers_far() {
    let q = vector_of("how am I charging customers");
    let near = vector_of("SampleCo pricing: ₹399/month for Pro");
    let far = vector_of("Pasta recipe for dinner");
    assert!(rank::dot(&q, &near) > 0.4);
    assert!(rank::dot(&q, &far) < 0.05);
    assert_eq!(q.len(), DIM);
}

// ---------------- Storage ----------------

#[test]
fn only_captured_notes_wait_for_embedding_and_storing_completes_them() {
    let host = TestHost::new(McpAccess::ReadWrite);
    let a = save(&host, "alpha note about pricing");
    let b = save(&host, "beta note about dogs");
    {
        let mut c = host.conn.lock().unwrap();
        db::insert_imported(
            &mut c,
            &[db::ImportedMessage {
                external_id: "m1".into(),
                origin: "chatgpt",
                content: "imported chat".into(),
                prompt: String::new(),
                title: "Chat".into(),
                source_app: "ChatGPT".into(),
                source_url: String::new(),
                created_at: "2026-01-01T00:00:00+00:00".into(),
            }],
        )
        .unwrap();
    }
    let m = fake();
    let mut c = host.conn.lock().unwrap();
    let pending = store::pending(&c, m.model_id(), 10).unwrap();
    let mut ids: Vec<i64> = pending.iter().map(|p| p.id).collect();
    ids.sort();
    assert_eq!(ids, vec![a, b], "imports are never embedded");
    assert_eq!(store::progress(&c, m.model_id()).unwrap(), (0, 2));

    assert_eq!(store::index_all(&mut c, m.as_ref()).unwrap(), 2);
    assert!(store::pending(&c, m.model_id(), 10).unwrap().is_empty());
    assert_eq!(store::progress(&c, m.model_id()).unwrap(), (2, 2));
}

#[test]
fn an_edited_note_is_embedded_again_and_an_unchanged_one_is_not() {
    let host = TestHost::new(McpAccess::ReadWrite);
    let id = save(&host, "alpha note");
    let m = Arc::new(FakeEmbedder::default());
    let mut c = host.conn.lock().unwrap();
    store::index_all(&mut c, m.as_ref()).unwrap();
    let calls = m.calls.load(std::sync::atomic::Ordering::SeqCst);
    store::index_all(&mut c, m.as_ref()).unwrap();
    assert_eq!(m.calls.load(std::sync::atomic::Ordering::SeqCst), calls, "nothing changed, nothing embedded");

    // updated_at has one-second resolution in some paths: make the edit visibly later.
    c.execute("UPDATE items SET updated_at = '2999-01-01T00:00:00+00:00' WHERE id = ?1", [id]).unwrap();
    let pending = store::pending(&c, m.model_id(), 10).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, id);
}

#[test]
fn vectors_from_another_model_are_never_used_and_get_replaced() {
    let host = TestHost::new(McpAccess::ReadWrite);
    save(&host, "alpha note about pricing");
    let m = fake();
    let mut c = host.conn.lock().unwrap();
    store::index_all(&mut c, m.as_ref()).unwrap();
    let q = m.embed_query("pricing").unwrap();
    assert_eq!(store::search(&c, "fake-1", &q, Scope::Everything, 5).unwrap().len(), 1);
    assert!(store::search(&c, "some-other-model", &q, Scope::Everything, 5).unwrap().is_empty());
    assert_eq!(store::pending(&c, "some-other-model", 5).unwrap().len(), 1);
}

#[test]
fn storing_is_refused_when_the_note_changed_while_its_vectors_were_made() {
    let host = TestHost::new(McpAccess::ReadWrite);
    let id = save(&host, "alpha note");
    let m = fake();
    let mut c = host.conn.lock().unwrap();
    let p = store::pending(&c, m.model_id(), 5).unwrap().remove(0);
    c.execute("UPDATE items SET updated_at = '2999-01-01T00:00:00+00:00' WHERE id = ?1", [id]).unwrap();
    let v = m.embed_passages(&p.passages).unwrap();
    assert!(!store::store(&mut c, &p, m.model_id(), &v).unwrap());
    let n: i64 = c.query_row("SELECT COUNT(*) FROM item_chunks", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
    // A wrong number of vectors is refused too.
    let p2 = store::pending(&c, m.model_id(), 5).unwrap().remove(0);
    assert!(!store::store(&mut c, &p2, m.model_id(), &[]).unwrap());
}

#[test]
fn search_ranks_by_meaning_respects_scope_and_keeps_the_best_passage_per_note() {
    let host = TestHost::new(McpAccess::ReadWrite);
    let pricing = save(&host, "SampleCo pricing: 399 rupees per month for Pro");
    let pasta = save(&host, "Pasta recipe for dinner tonight");
    // A long note with the relevant words only in a later passage.
    let mut long: Vec<String> = (0..400).map(|i| format!("filler{i}")).collect();
    long.extend("our customers pay a monthly fee".split(' ').map(String::from));
    let long_id = save(&host, &long.join(" "));
    let project = {
        let c = host.conn.lock().unwrap();
        let p = db::create_project(&c, "Work").unwrap();
        db::set_item_project(&c, pricing, Some(p.id)).unwrap();
        p.id
    };
    let m = fake();
    let mut c = host.conn.lock().unwrap();
    store::index_all(&mut c, m.as_ref()).unwrap();
    let q = m.embed_query("how am I charging customers").unwrap();

    let all = store::search(&c, m.model_id(), &q, Scope::Everything, 10).unwrap();
    assert_eq!(all.iter().map(|(id, _)| *id).filter(|id| *id == long_id).count(), 1, "one entry per note");
    // The long note's best passage is the one holding the relevant words: it matches as well as
    // the short pricing note does, and both beat the unrelated note.
    let place = |id: i64| all.iter().position(|(x, _)| *x == id).unwrap();
    assert!(place(pricing) < 2 && place(long_id) < 2, "{all:?}");
    assert!(all.iter().position(|(id, _)| *id == long_id).unwrap() < all.iter().position(|(id, _)| *id == pasta).unwrap());

    let in_project = store::search(&c, m.model_id(), &q, Scope::Project(project), 10).unwrap();
    assert_eq!(in_project.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![pricing]);
    let inbox = store::search(&c, m.model_id(), &q, Scope::Inbox, 10).unwrap();
    assert!(inbox.iter().all(|(id, _)| *id != pricing));
    assert_eq!(store::search(&c, m.model_id(), &q, Scope::Everything, 1).unwrap().len(), 1);
}

#[test]
fn deleting_a_note_or_the_library_removes_its_vectors() {
    let host = TestHost::new(McpAccess::ReadWrite);
    let a = save(&host, "alpha note");
    save(&host, "beta note");
    host.use_embedder(fake());
    let c = host.conn.lock().unwrap();
    let count = |c: &rusqlite::Connection| -> (i64, i64) {
        (
            c.query_row("SELECT COUNT(*) FROM item_chunks", [], |r| r.get(0)).unwrap(),
            c.query_row("SELECT COUNT(*) FROM item_embeddings", [], |r| r.get(0)).unwrap(),
        )
    };
    assert_eq!(count(&c), (2, 2));
    db::delete_item(&c, a).unwrap();
    assert_eq!(count(&c), (1, 1));
    db::delete_library(&c).unwrap();
    assert_eq!(count(&c), (0, 0));
}

#[test]
fn forget_all_clears_every_vector() {
    let host = TestHost::new(McpAccess::ReadWrite);
    save(&host, "alpha note");
    host.use_embedder(fake());
    let c = host.conn.lock().unwrap();
    store::forget_all(&c).unwrap();
    assert_eq!(store::progress(&c, "fake-1").unwrap(), (0, 1));
}

// ---------------- recall with meaning ----------------

const PRICING: &str = "SampleCo pricing: ₹399/month for Pro";

#[test]
fn recall_finds_a_note_that_shares_no_words_with_the_question() {
    let host = TestHost::new(McpAccess::ReadWrite);
    save(&host, PRICING);
    save(&host, "Pasta recipe for dinner tonight");

    let q = json!({"query": "how am I charging customers"});
    let before = call(&host, "recall", q.clone());
    assert!(!before.text.contains("SampleCo"), "words alone cannot find it: {}", before.text);

    host.use_embedder(fake());
    let after = call(&host, "recall", q);
    assert!(!after.is_error, "{}", after.text);
    assert!(after.text.contains("SampleCo pricing"), "{}", after.text);
    assert!(!after.text.contains("Pasta"), "an unrelated note is not offered: {}", after.text);
    assert!(!after.text.contains("not available"), "{}", after.text);
}

#[test]
fn recall_merges_word_matches_and_meaning_matches() {
    let host = TestHost::new(McpAccess::ReadWrite);
    let by_words = save(&host, "Discuss the giraffe budget with the zoo");
    let by_meaning = save(&host, "Subscription fee is 399 rupees monthly");
    host.use_embedder(fake());
    let r = call(&host, "recall", json!({"query": "giraffe charging"}));
    let pos = |id: i64| r.text.find(&format!("[{id}]")).unwrap_or(usize::MAX);
    assert!(pos(by_words) != usize::MAX && pos(by_meaning) != usize::MAX, "both kinds are returned: {}", r.text);
}

#[test]
fn a_note_saved_later_is_found_once_it_is_indexed() {
    let host = TestHost::new(McpAccess::ReadWrite);
    host.use_embedder(fake());
    save(&host, PRICING);
    let q = json!({"query": "how am I charging customers"});
    assert!(!call(&host, "recall", q.clone()).text.contains("SampleCo"), "not indexed yet");
    host.reindex();
    assert!(call(&host, "recall", q).text.contains("SampleCo"));
}

#[test]
fn recall_respects_the_project_filter_with_meaning() {
    let host = TestHost::new(McpAccess::ReadWrite);
    let id = save(&host, PRICING);
    {
        let c = host.conn.lock().unwrap();
        db::create_project(&c, "Work").unwrap();
        db::create_project(&c, "Home").unwrap();
        let work = db::list_projects(&c).unwrap().into_iter().find(|p| p.name == "Work").unwrap();
        db::set_item_project(&c, id, Some(work.id)).unwrap();
    }
    host.use_embedder(fake());
    let q = |p: &str| call(&host, "recall", json!({"query": "how am I charging customers", "project": p})).text;
    assert!(q("Work").contains("SampleCo"));
    assert!(!q("Home").contains("SampleCo"));
    assert!(!q("Inbox").contains("SampleCo"));
}

#[test]
fn recall_says_so_when_search_by_meaning_is_on_but_not_ready() {
    let host = TestHost::new(McpAccess::ReadWrite);
    save(&host, "giraffe facts");
    host.set_semantic(true);
    let r = call(&host, "recall", json!({"query": "giraffe"}));
    assert!(r.text.contains("giraffe facts"), "{}", r.text);
    assert!(r.text.contains("words only"), "{}", r.text);
}

#[test]
fn a_failing_model_falls_back_to_words_and_says_so() {
    let host = TestHost::new(McpAccess::ReadWrite);
    save(&host, "giraffe facts");
    host.use_embedder(fake());
    host.set_embedder(Arc::new(FakeEmbedder::failing()));
    let r = call(&host, "recall", json!({"query": "giraffe"}));
    assert!(!r.is_error, "{}", r.text);
    assert!(r.text.contains("giraffe facts") && r.text.contains("words only"), "{}", r.text);
}

#[test]
fn without_the_setting_recall_says_nothing_about_meaning() {
    let host = TestHost::new(McpAccess::ReadWrite);
    save(&host, "giraffe facts");
    let r = call(&host, "recall", json!({"query": "giraffe"}));
    assert!(!r.text.contains("words only") && !r.text.contains("meaning"), "{}", r.text);
}

// ---------------- save_memory near-duplicates ----------------

#[test]
fn a_near_duplicate_is_reported_instead_of_saved_unless_forced() {
    let host = TestHost::new(McpAccess::ReadWrite);
    let first = save(&host, "Pricing is 399 rupees per month for the Pro plan");
    host.use_embedder(fake());

    let again = call(&host, "save_memory", json!({"text": "pricing is 399 rupees per month for the pro plan!!"}));
    assert!(!again.is_error, "{}", again.text);
    assert!(again.text.contains("Nothing was saved"), "{}", again.text);
    assert!(again.text.contains(&format!("update_memory with id {first}")), "{}", again.text);
    assert!(again.text.contains("force"), "{}", again.text);
    let count: i64 = host.conn.lock().unwrap().query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 1);

    let forced = call(&host, "save_memory", json!({"text": "pricing is 399 rupees per month for the pro plan!!", "force": true}));
    assert!(forced.text.starts_with("Saved as memory"), "{}", forced.text);
    let count: i64 = host.conn.lock().unwrap().query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 2);
}

#[test]
fn an_exact_duplicate_still_gets_the_plain_message() {
    let host = TestHost::new(McpAccess::ReadWrite);
    let first = save(&host, "Pricing is 399 rupees per month for the Pro plan");
    host.use_embedder(fake());
    let r = call(&host, "save_memory", json!({"text": "Pricing is 399 rupees per month for the Pro plan"}));
    assert!(r.text.contains("already saved") && r.text.contains(&format!("[{first}]")), "{}", r.text);
}

#[test]
fn a_different_note_is_saved_normally_with_meaning_on() {
    let host = TestHost::new(McpAccess::ReadWrite);
    save(&host, "Pricing is 399 rupees per month for the Pro plan");
    host.use_embedder(fake());
    let r = call(&host, "save_memory", json!({"text": "Pasta recipe for dinner tonight"}));
    assert!(r.text.starts_with("Saved as memory"), "{}", r.text);
}

#[test]
fn a_failing_model_never_blocks_saving() {
    let host = TestHost::new(McpAccess::ReadWrite);
    host.use_embedder(fake());
    host.set_embedder(Arc::new(FakeEmbedder::failing()));
    let r = call(&host, "save_memory", json!({"text": "A note that must be saved"}));
    assert!(r.text.starts_with("Saved as memory"), "{}", r.text);
}

#[test]
fn the_save_tool_offers_the_force_option() {
    let defs = tools::definitions(McpAccess::ReadWrite);
    let save = defs.iter().find(|t| t["name"] == "save_memory").unwrap();
    assert_eq!(save["inputSchema"]["properties"]["force"]["type"], "boolean");
}

// ---------------- The real model (run by hand: it downloads about 36 MB) ----------------
//
//   cargo test --lib real_model -- --ignored --nocapture
//
// Set RECALLOS_MODEL_DIR to keep the download between runs.

fn real_model() -> Arc<dyn TextEmbedder> {
    use super::model;
    let dir = std::env::var_os("RECALLOS_MODEL_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("recallos-real-model"));
    if !model::is_downloaded(&dir) {
        tauri::async_runtime::block_on(model::download(&dir, |done, total| {
            if done == total || done % 8_000_000 < 70_000 {
                eprintln!("downloaded {done} of {total}");
            }
        }))
        .unwrap();
    }
    Arc::new(model::OnnxEmbedder::load(&dir).unwrap())
}

#[test]
#[ignore = "downloads the real model"]
fn real_model_near_duplicate_pairs() {
    let m = real_model();
    let cos = |a: &str, b: &str| {
        let x = m.embed_passages(&[a.to_string()]).unwrap().remove(0);
        let y = m.embed_passages(&[b.to_string()]).unwrap().remove(0);
        super::rank::dot(&x, &y)
    };
    let original = "SampleCo pricing: ₹399/month for Pro, ₹99/month for Starter.";
    // Same note, lightly reworded: should count as "the same note".
    let same = [
        "sampleco pricing: ₹399 per month for Pro, ₹99 per month for Starter!",
        "SampleCo pricing - Pro is ₹399/month and Starter is ₹99/month.",
        "SampleCo pricing: ₹399/month for Pro, ₹99/month for Starter. Annual plans get two months free.",
    ];
    // Related but different notes: must not be blocked from saving.
    let different = [
        "SampleCo pricing: ₹499/month for Pro, ₹149/month for Starter.",
        "SampleCo roadmap: ship the billing dashboard in January.",
        "Demo Local pricing: ₹199/month for the Basic plan.",
    ];
    for t in same {
        eprintln!("same      {:.3}  {t}", cos(original, t));
    }
    // What a saved note's passage looks like next to the text an AI app is about to save.
    let stored = super::chunk::passage_of("", "", "e2e-meaning", "E2E SampleCo pricing: ₹399/month for Pro, ₹99/month for Starter.");
    let fresh = super::chunk::passage_of("", "", "e2e-meaning", "e2e sampleco pricing: ₹399 per month for Pro, ₹99 per month for Starter!");
    let bare = super::chunk::passage_of("", "", "", "e2e sampleco pricing: ₹399 per month for Pro, ₹99 per month for Starter!");
    eprintln!("tags both sides {:.3}, tags on one side only {:.3}", cos(&stored, &fresh), cos(&stored, &bare));
    for t in different {
        eprintln!("different {:.3}  {t}", cos(original, t));
    }
}

#[test]
#[ignore = "downloads the real model"]
fn real_model_paraphrase_and_floor() {
    let m = real_model();
    let notes = [
        "SampleCo pricing: ₹399/month for Pro, ₹99/month for Starter. Annual plans get two months free.",
        "Standup notes: the login bug is caused by an expired refresh token. Fix goes out Thursday.",
        "Pasta recipe: boil 200g spaghetti, fry garlic in olive oil, add chilli flakes and parsley.",
        "Trip to Goa in March: book the flight by February, hotel near Palolem beach.",
        "Decision: we use PostgreSQL with pgvector for the memory store, not a separate vector database.",
        "My dog Bruno needs his vaccination booster next month. Vet is Dr. Mehta on MG Road.",
        "Invoice template: include GSTIN, due date net 15, and bank details on the footer.",
        "Reading list: Designing Data-Intensive Applications, The Pragmatic Programmer.",
    ];
    let host = TestHost::new(McpAccess::ReadWrite);
    let ids: Vec<i64> = notes.iter().map(|n| save(&host, n)).collect();
    host.use_embedder(m.clone());
    let cases = [
        ("how am I charging customers", 0),
        ("what did we decide about the database", 4),
        ("why can't users sign in", 1),
        ("what should I cook tonight", 2),
        ("when is my pet due at the vet", 5),
        ("what do I need on a bill I send a client", 6),
        ("holiday plans", 3),
    ];
    let mut worst_hit = 1.0f32;
    let mut best_miss = 0.0f32;
    for (q, want) in cases {
        let v = m.embed_query(q).unwrap();
        let c = host.conn.lock().unwrap();
        let found = store::search(&c, m.model_id(), &v, Scope::Everything, 8).unwrap();
        eprintln!("{q:?}");
        for (id, s) in &found {
            let mark = if *id == ids[want] { "  <== expected" } else { "" };
            eprintln!("    {s:.3} [{id}] {}{mark}", &notes[ids.iter().position(|x| x == id).unwrap()][..36]);
        }
        let place = found.iter().position(|(id, _)| *id == ids[want]).unwrap();
        assert!(place < 3, "{q:?}: the right note came {}th", place + 1);
        let hit = found[place].1;
        worst_hit = worst_hit.min(hit);
        best_miss = best_miss.max(found.iter().filter(|(id, _)| *id != ids[want]).map(|(_, s)| *s).fold(0.0, f32::max));
    }
    for q in ["weather on mars", "quantum chromodynamics lecture", "zzzz qqqq"] {
        let v = m.embed_query(q).unwrap();
        let c = host.conn.lock().unwrap();
        let found = store::search(&c, m.model_id(), &v, Scope::Everything, 8).unwrap();
        eprintln!("unrelated {q:?}: scores {:?}", found.iter().map(|(_, s)| format!("{s:.3}")).collect::<Vec<_>>());
    }
    eprintln!("lowest score of a correct note {worst_hit:.3}; highest score of a wrong note {best_miss:.3}; floor {}", m.min_similarity());
    let r = call(&host, "recall", json!({"query": "how am I charging customers"}));
    assert!(r.text.contains("SampleCo pricing"), "{}", r.text);
}

#[test]
#[ignore = "downloads the real model"]
fn real_model_speed_and_ten_thousand_notes() {
    use std::time::Instant;
    let m = real_model();
    let t = Instant::now();
    let q = m.embed_query("how am I charging customers").unwrap();
    eprintln!("one question: {:?}", t.elapsed());
    let passages: Vec<String> = (0..16).map(|i| format!("{} {i}", "word ".repeat(150))).collect();
    let t = Instant::now();
    m.embed_passages(&passages).unwrap();
    eprintln!("16 passages of 150 words: {:?}", t.elapsed());

    // 10,000 notes with two passages each, as random unit vectors.
    let host = TestHost::new(McpAccess::ReadWrite);
    let mut c = host.conn.lock().unwrap();
    let tx = c.transaction().unwrap();
    let mut seed: u64 = 0x9E3779B97F4A7C15;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % 20_000) as f32 / 10_000.0 - 1.0
    };
    for i in 0..10_000i64 {
        tx.execute(
            "INSERT INTO items (content, created_at, updated_at) VALUES (?1, '2026-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00')",
            rusqlite::params![format!("note {i}")],
        )
        .unwrap();
        let id = tx.last_insert_rowid();
        tx.execute("INSERT INTO item_embeddings (item_id, item_updated_at, model, embedded_at) VALUES (?1, '2026-01-01T00:00:00+00:00', ?2, '')", rusqlite::params![id, m.model_id()]).unwrap();
        for ord in 0..2 {
            let mut v: Vec<f32> = (0..DIM).map(|_| next()).collect();
            rank::normalize(&mut v);
            tx.execute("INSERT INTO item_chunks (item_id, ord, vec) VALUES (?1, ?2, ?3)", rusqlite::params![id, ord, rank::to_blob(&v)]).unwrap();
        }
    }
    tx.commit().unwrap();
    let t = Instant::now();
    let found = store::search(&c, m.model_id(), &q, Scope::Everything, 50).unwrap();
    let took = t.elapsed();
    eprintln!("search over 10,000 notes (20,000 passages): {took:?}, {} results", found.len());
    assert!(took.as_secs_f32() < 2.0, "the PRD allows 2 s");
}
