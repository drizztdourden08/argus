//! The 3-way board merge: one-sided, both-sided, deleted and added with the same id.
//! Keep rule: K3.
// test-tag: standard

use argus_store::merge;
use serde_json::{Value, json};

fn base() -> Value {
    json!({"v": 1, "items": {"I-1": {"s": "open"}, "I-2": {"s": "open"}}})
}

#[test]
fn a_doc_changed_on_one_side_takes_that_side() {
    let mut file = base();
    file["items"]["I-1"] = json!({"s": "file"});
    let mut truth = base();
    truth["items"]["I-2"] = json!({"s": "truth"});
    let merged = merge(&base(), &file, &truth);
    assert!(!merged.conflict);
    assert_eq!(merged.board["items"]["I-1"], json!({"s": "file"}));
    assert_eq!(merged.board["items"]["I-2"], json!({"s": "truth"}));
}

#[test]
fn a_doc_changed_on_both_sides_takes_the_file_and_flags_a_conflict() {
    let mut file = base();
    file["items"]["I-1"] = json!({"s": "file"});
    let mut truth = base();
    truth["items"]["I-1"] = json!({"s": "truth"});
    let merged = merge(&base(), &file, &truth);
    assert!(merged.conflict);
    assert_eq!(merged.board["items"]["I-1"], json!({"s": "file"}));
}

#[test]
fn the_same_change_on_both_sides_is_no_conflict() {
    let mut both = base();
    both["items"]["I-1"] = json!({"s": "done"});
    let merged = merge(&base(), &both, &both);
    assert!(!merged.conflict);
    assert_eq!(merged.board, both);
}

#[test]
fn a_delete_on_one_side_of_an_untouched_doc_wins() {
    let mut file = base();
    file["items"].as_object_mut().unwrap().shift_remove("I-1");
    let merged = merge(&base(), &file, &base());
    assert!(!merged.conflict);
    assert_eq!(merged.board, file);
    let mut truth = base();
    truth["items"].as_object_mut().unwrap().shift_remove("I-2");
    let merged = merge(&base(), &base(), &truth);
    assert!(!merged.conflict);
    assert_eq!(merged.board, truth);
}

#[test]
fn a_delete_against_an_edit_keeps_the_file_side() {
    let mut file = base();
    file["items"].as_object_mut().unwrap().shift_remove("I-1");
    let mut truth = base();
    truth["items"]["I-1"] = json!({"s": "edited"});
    let merged = merge(&base(), &file, &truth);
    assert!(merged.conflict);
    assert_eq!(merged.board["items"].get("I-1"), None);
}

#[test]
fn the_same_id_added_on_both_sides_takes_the_file() {
    let mut file = base();
    file["items"]["I-3"] = json!({"s": "file"});
    let mut truth = base();
    truth["items"]["I-3"] = json!({"s": "truth"});
    let merged = merge(&base(), &file, &truth);
    assert!(merged.conflict);
    assert_eq!(merged.board["items"]["I-3"], json!({"s": "file"}));
}

#[test]
fn a_doc_added_on_one_side_is_kept_after_the_file_members() {
    let mut truth = base();
    truth["items"]["I-3"] = json!({"s": "new"});
    let merged = merge(&base(), &base(), &truth);
    assert!(!merged.conflict);
    let ids: Vec<&String> = merged.board["items"].as_object().unwrap().keys().collect();
    assert_eq!(ids, ["I-1", "I-2", "I-3"]);
}

#[test]
fn scalar_fields_merge_like_docs() {
    let mut file = base();
    file["v"] = json!(2);
    let merged = merge(&base(), &file, &base());
    assert_eq!(merged.board["v"], json!(2));
    assert!(!merged.conflict);
    let mut truth = base();
    truth["v"] = json!(3);
    let merged = merge(&base(), &file, &truth);
    assert_eq!(merged.board["v"], json!(2));
    assert!(merged.conflict);
}
