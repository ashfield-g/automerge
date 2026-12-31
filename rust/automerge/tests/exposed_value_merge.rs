//! The patches of merges that delete the value showing and bring others.

use automerge::transaction::Transactable;
use automerge::{
    ActorId, AutoCommit, ObjId, ObjType, PatchAction, Prop, ReadDoc, ScalarValue, Value, ROOT,
};
use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};

/// The objects the tests put values in: a map, a list and a text.
struct Objects {
    map: ObjId,
    list: ObjId,
    text: ObjId,
}

/// What a reader who follows the patches holds.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    map: Option<String>,
    list: Vec<String>,
    text: String,
}

fn actor(n: u8) -> ActorId {
    ActorId::from([n; 4])
}

/// A document of a map, a list and a text, with one value in each.
fn document() -> (AutoCommit, Objects) {
    let mut doc = AutoCommit::new().with_actor(actor(1));
    let map = doc.put_object(ROOT, "map", ObjType::Map).unwrap();
    let list = doc.put_object(ROOT, "list", ObjType::List).unwrap();
    let text = doc.put_object(ROOT, "text", ObjType::Text).unwrap();
    doc.put(&map, "key", "a").unwrap();
    doc.insert(&list, 0, "a").unwrap();
    doc.splice_text(&text, 0, 0, "a").unwrap();
    doc.update_diff_cursor();
    (doc, Objects { map, list, text })
}

/// A value without its quotes; a counter's number.
fn said(value: &Value<'_>) -> String {
    match value {
        Value::Scalar(s) => match s.as_ref() {
            ScalarValue::Counter(c) => i64::from(c).to_string(),
            other => other.as_str().unwrap().to_string(),
        },
        Value::Object(o) => panic!("unexpected object {o:?}"),
    }
}

/// What `doc` holds.
fn held(doc: &AutoCommit, at: &Objects) -> Shown {
    Shown {
        map: doc.get(&at.map, "key").unwrap().map(|(v, _)| said(&v)),
        list: (0..doc.length(&at.list))
            .map(|i| said(&doc.get(&at.list, i).unwrap().unwrap().0))
            .collect(),
        text: doc.text(&at.text).unwrap(),
    }
}

/// Applies `doc`'s patches since they were last asked for to `shown`.
fn follow(doc: &mut AutoCommit, shown: &mut Shown) {
    for patch in doc.diff_incremental() {
        match patch.action {
            PatchAction::PutMap { value, .. } => shown.map = Some(said(&value.0)),
            PatchAction::DeleteMap { .. } => shown.map = None,
            PatchAction::PutSeq { index, value, .. } => shown.list[index] = said(&value.0),
            PatchAction::Insert { index, values } => {
                let values: Vec<_> = values.iter().map(|v| said(&v.0)).collect();
                shown.list.splice(index..index, values);
            }
            PatchAction::DeleteSeq { index, length }
                if patch.path.last().unwrap().1 == Prop::from("list") =>
            {
                shown.list.drain(index..index + length);
            }
            // The text is ASCII, so its bytes are its characters.
            PatchAction::DeleteSeq { index, length } => {
                shown.text.replace_range(index..index + length, "");
            }
            PatchAction::SpliceText { index, value, .. } => {
                shown.text.insert_str(index, &value.make_string());
            }
            PatchAction::Increment { prop, value } => {
                let old = match &prop {
                    Prop::Map(_) => shown.map.as_mut().unwrap(),
                    Prop::Seq(i) => &mut shown.list[*i],
                };
                *old = (old.parse::<i64>().unwrap() + value).to_string();
            }
            PatchAction::Conflict { .. } => {}
            other => panic!("unexpected patch {other:?}"),
        }
    }
}

/// Puts `value` in the map, the list and the text of `doc`.
fn put_all(doc: &mut AutoCommit, at: &Objects, value: &str) {
    doc.put(&at.map, "key", value).unwrap();
    doc.put(&at.list, 0, value).unwrap();
    doc.put(&at.text, 0, value).unwrap();
}

/// Deletes the value of the map, the list and the text of `doc`.
fn delete_all(doc: &mut AutoCommit, at: &Objects) {
    doc.delete(&at.map, "key").unwrap();
    doc.delete(&at.list, 0).unwrap();
    doc.delete(&at.text, 0).unwrap();
}

/// What the patches of a merge show, where the value showing is deleted
/// and a smaller one arrives with that, `beneath` standing already between
/// the two.
fn after_a_smaller_value_arrives(beneath: bool) -> (Shown, Shown) {
    let (mut doc, at) = document();
    let [mut c, mut v1, mut v2] = [2, 3, 4].map(|n| doc.fork().with_actor(actor(n)));
    put_all(&mut c, &at, "small");
    put_all(&mut v1, &at, "beneath");
    put_all(&mut v2, &at, "won");
    let mut later = v2.fork().with_actor(actor(5));
    if beneath {
        doc.merge(&mut v1).unwrap();
    }
    doc.merge(&mut v2).unwrap();
    doc.update_diff_cursor();
    let mut shown = held(&doc, &at);
    assert_eq!(shown.text, "won");
    delete_all(&mut later, &at);
    later.merge(&mut c).unwrap();
    doc.merge(&mut later).unwrap();
    follow(&mut doc, &mut shown);
    (shown, held(&doc, &at))
}

/// The value beneath the deleted one shows, and the patches say so.
#[test]
fn the_value_beneath_a_deleted_one_shows_though_a_smaller_arrives() {
    let (shown, held) = after_a_smaller_value_arrives(true);
    assert_eq!(held.text, "beneath");
    assert_eq!(shown, held);
}

/// With none beneath it is the smaller value that shows.
#[test]
fn a_smaller_value_shows_as_the_only_other_is_deleted() {
    let (shown, held) = after_a_smaller_value_arrives(false);
    assert_eq!(held.text, "small");
    assert_eq!(shown, held);
}

/// A counter that goes on winning as the value beneath it is deleted, or
/// shows as the one above it is, keeps what it was incremented by.
#[test]
fn a_counter_keeps_its_increments_as_another_value_is_deleted() {
    for counter_wins in [true, false] {
        let (mut doc, at) = document();
        let [mut low, mut high] = [2, 3].map(|n| doc.fork().with_actor(actor(n)));
        let (counter, other) = match counter_wins {
            true => (&mut high, &mut low),
            false => (&mut low, &mut high),
        };
        counter
            .put(&at.map, "key", ScalarValue::counter(5))
            .unwrap();
        counter.put(&at.list, 0, ScalarValue::counter(5)).unwrap();
        other.put(&at.map, "key", "other").unwrap();
        other.put(&at.list, 0, "other").unwrap();
        let mut later = other.fork().with_actor(actor(4));
        counter.increment(&at.map, "key", 2).unwrap();
        counter.increment(&at.list, 0, 2).unwrap();
        doc.merge(&mut low).unwrap();
        doc.merge(&mut high).unwrap();
        doc.update_diff_cursor();
        let mut shown = held(&doc, &at);
        later.delete(&at.map, "key").unwrap();
        later.delete(&at.list, 0).unwrap();
        doc.merge(&mut later).unwrap();
        follow(&mut doc, &mut shown);
        assert_eq!(shown.map.as_deref(), Some("7"), "wins: {counter_wins}");
        assert_eq!(shown.list, ["7"], "wins: {counter_wins}");
        assert_eq!(shown, held(&doc, &at));
    }
}

/// The patches of any merge lead to what the document holds, the copies
/// having merged each other first.
#[test]
fn patches_lead_to_what_the_document_holds() {
    for seed in 0..600 {
        let mut rng = StdRng::seed_from_u64(seed);
        let (mut doc, at) = document();
        let mut copies: Vec<_> = (2..=5).map(|n| doc.fork().with_actor(actor(n))).collect();
        for step in 0..14 {
            let n = rng.random_range(0..copies.len());
            if rng.random_range(0..3) == 0 {
                let mut other = copies[rng.random_range(0..copies.len())].clone();
                copies[n].merge(&mut other).unwrap();
            } else {
                edit(&mut copies[n], &at, &mut rng);
                copies[n].commit();
            }
            if rng.random_range(0..3) == 0 {
                let mut shown = held(&doc, &at);
                doc.merge(&mut copies[n]).unwrap();
                follow(&mut doc, &mut shown);
                assert_eq!(shown, held(&doc, &at), "seed {seed}, step {step}");
            }
        }
    }
}

/// One edit of the map, the list or the text.
fn edit(doc: &mut AutoCommit, at: &Objects, rng: &mut StdRng) {
    let value = ["x", "yy", "zzz"][rng.random_range(0..3)];
    let action = rng.random_range(0..5);
    match rng.random_range(0..3) {
        0 => match action {
            0 => doc.delete(&at.map, "key").unwrap(),
            1 => (doc.put(&at.map, "key", ScalarValue::counter(5))).unwrap(),
            2 if is_counter(doc, &at.map, "key") => doc.increment(&at.map, "key", 1).unwrap(),
            _ => doc.put(&at.map, "key", value).unwrap(),
        },
        1 => {
            let length = doc.length(&at.list);
            let i = rng.random_range(0..=length);
            match action {
                0 if i < length => doc.delete(&at.list, i).unwrap(),
                1 if i < length => doc.put(&at.list, i, ScalarValue::counter(5)).unwrap(),
                2 if i < length && is_counter(doc, &at.list, i) => {
                    doc.increment(&at.list, i, 1).unwrap();
                }
                _ if i < length => doc.put(&at.list, i, value).unwrap(),
                _ => doc.insert(&at.list, i, value).unwrap(),
            }
        }
        _ => {
            let length = doc.length(&at.text);
            let i = rng.random_range(0..=length);
            match action {
                0 if i < length => doc.delete(&at.text, i).unwrap(),
                _ if i < length => doc.put(&at.text, i, value).unwrap(),
                _ => doc.splice_text(&at.text, i, 0, "i").unwrap(),
            }
        }
    }
}

/// Whether the value showing at `prop` is a counter.
fn is_counter<P: Into<Prop>>(doc: &AutoCommit, obj: &ObjId, prop: P) -> bool {
    matches!(doc.get(obj, prop).unwrap(), Some((Value::Scalar(s), _)) if s.is_counter())
}
