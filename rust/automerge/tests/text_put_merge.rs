//! Values put on a text's characters, and the patches of merging them.

use automerge::transaction::Transactable;
use automerge::{ActorId, AutoCommit, ObjId, ObjType, PatchAction, ReadDoc, ROOT};
use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};

/// A document of a text "ab", and the text.
fn text_doc() -> (AutoCommit, ObjId) {
    let mut doc = AutoCommit::new().with_actor(ActorId::from([1u8; 4]));
    let text = doc.put_object(ROOT, "text", ObjType::Text).unwrap();
    doc.splice_text(&text, 0, 0, "ab").unwrap();
    doc.update_diff_cursor();
    (doc, text)
}

/// Applies `doc`'s patches since they were last asked for to `shown`.
fn follow(doc: &mut AutoCommit, text: &ObjId, shown: &mut Vec<char>) {
    for patch in doc.diff_incremental() {
        assert_eq!(&patch.obj, text);
        match patch.action {
            PatchAction::SpliceText { index, value, .. } => {
                shown.splice(index..index, value.make_string().chars());
            }
            PatchAction::DeleteSeq { index, length } => {
                shown.drain(index..index + length);
            }
            PatchAction::Conflict { .. } => {}
            other => panic!("unexpected patch {other:?}"),
        }
    }
}

/// Deleting the value that lost leaves the one that won showing: no value
/// is replaced, and no patch is made.
#[test]
fn deleting_the_losing_value_of_a_character_changes_no_text() {
    let (mut doc, text) = text_doc();
    let mut a = doc.fork().with_actor(ActorId::from([2u8; 4]));
    let mut b = doc.fork().with_actor(ActorId::from([3u8; 4]));
    a.put(&text, 0, "losing").unwrap();
    b.put(&text, 0, "won").unwrap();
    let mut later = a.fork().with_actor(ActorId::from([4u8; 4]));
    doc.merge(&mut a).unwrap();
    doc.merge(&mut b).unwrap();
    assert_eq!(doc.text(&text).unwrap(), "wonb");
    doc.update_diff_cursor();
    // Deletes only the value it knows, the one that lost.
    later.delete(&text, 0).unwrap();
    doc.merge(&mut later).unwrap();
    assert_eq!(doc.text(&text).unwrap(), "wonb");
    assert_eq!(doc.diff_incremental(), vec![]);
}

/// The patches of any merge make the text the document holds, whatever
/// widths the values put on its characters have.
#[test]
fn patches_follow_the_text_as_values_put_on_its_characters_merge() {
    for seed in 0..1_500 {
        let mut rng = StdRng::seed_from_u64(seed);
        let (mut doc, text) = text_doc();
        let mut shown: Vec<char>;
        let mut actor = 2u8;
        for _ in 0..3 {
            let mut forks: Vec<_> = (0..rng.random_range(1..=3))
                .map(|_| {
                    actor += 1;
                    doc.fork().with_actor(ActorId::from([actor; 4]))
                })
                .collect();
            for d in forks.iter_mut().chain([&mut doc]) {
                for _ in 0..rng.random_range(0..3) {
                    let length = d.length(&text);
                    let at = rng.random_range(0..=length);
                    match rng.random_range(0..4) {
                        0 => d.splice_text(&text, at, 0, "i").unwrap(),
                        1 if at < length => d.delete(&text, at).unwrap(),
                        _ if at < length => {
                            let value = ["x", "yy", "zzz"][rng.random_range(0..3)];
                            d.put(&text, at, value).unwrap();
                        }
                        _ => {}
                    }
                }
            }
            // Its own edits' patches aren't what is tested here.
            doc.update_diff_cursor();
            shown = doc.text(&text).unwrap().chars().collect();
            for fork in &mut forks {
                doc.merge(fork).unwrap();
                follow(&mut doc, &text, &mut shown);
                let held = doc.text(&text).unwrap();
                assert_eq!(shown.iter().collect::<String>(), held, "seed {seed}");
            }
        }
    }
}

/// What follows a character or a list's value whose losing value is
/// deleted keeps its place in the patches.
#[test]
fn inserting_after_a_value_whose_loser_is_deleted_keeps_its_place() {
    let (mut doc, text) = text_doc();
    let list = doc.put_object(ROOT, "list", ObjType::List).unwrap();
    doc.insert(&list, 0, 1).unwrap();
    doc.insert(&list, 1, 5).unwrap();
    let mut a = doc.fork().with_actor(ActorId::from([2u8; 4]));
    let mut b = doc.fork().with_actor(ActorId::from([3u8; 4]));
    for (d, value) in [(&mut a, "losing"), (&mut b, "won")] {
        d.put(&text, 0, value).unwrap();
        d.put(&list, 0, value).unwrap();
    }
    let mut later = a.fork().with_actor(ActorId::from([4u8; 4]));
    doc.merge(&mut a).unwrap();
    doc.merge(&mut b).unwrap();
    doc.update_diff_cursor();
    later.delete(&text, 0).unwrap();
    later.splice_text(&text, 1, 0, "c").unwrap();
    later.delete(&list, 0).unwrap();
    later.insert(&list, 1, 2).unwrap();
    doc.merge(&mut later).unwrap();
    assert_eq!(doc.text(&text).unwrap(), "wonbc");
    let placed: Vec<_> = (doc.diff_incremental().into_iter())
        .filter_map(|patch| match patch.action {
            PatchAction::SpliceText { index, .. } => Some(("text", index)),
            PatchAction::Insert { index, .. } => Some(("list", index)),
            _ => None,
        })
        .collect();
    assert_eq!(placed, [("text", 4), ("list", 2)]);
}
