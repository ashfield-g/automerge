//! Deleting many elements at once must leave the document exactly as
//! deleting them one at a time would, byte for byte in the save, and must
//! roll back cleanly.

use automerge::marks::{ExpandMark, Mark};
use automerge::transaction::Transactable;
use automerge::{ActorId, AutoCommit, ObjId, ObjType, ReadDoc, ScalarValue, TextEncoding, ROOT};
use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};

const ENCODINGS: [TextEncoding; 4] = [
    TextEncoding::UnicodeCodePoint,
    TextEncoding::Utf8CodeUnit,
    TextEncoding::Utf16CodeUnit,
    TextEncoding::GraphemeCluster,
];

fn actor(n: u8) -> ActorId {
    ActorId::from(&[n; 16][..])
}

/// One random edit of the text and the list.
fn edit(rng: &mut StdRng, d: &mut AutoCommit, (text, list): (&ObjId, &ObjId), puts: bool) {
    let len = d.length(text);
    let at = rng.random_range(0..=len);
    match rng.random_range(0..7) {
        0 | 1 => d.splice_text(text, at, 0, "aé😀z").unwrap(),
        2 => {
            let del = rng.random_range(0..6).min(len - at);
            d.splice_text(text, at, del as isize, "b").unwrap();
        }
        3 if at < len && puts => {
            // two people's put on one character is a conflict
            let _ = d.put(text, at, "wide");
        }
        4 if at < len => {
            let mark = Mark::new("bold".to_string(), true, at, len);
            d.mark(text, mark, ExpandMark::Both).unwrap();
        }
        5 => {
            let i = rng.random_range(0..=d.length(list));
            d.insert(list, i, ScalarValue::counter(1)).unwrap();
        }
        _ => {
            let n = d.length(list);
            if n > 0 {
                let i = rng.random_range(0..n);
                if d.increment(list, i, 2).is_err() || rng.random_bool(0.3) {
                    d.put(list, i, ScalarValue::counter(5)).unwrap();
                }
            }
        }
    }
}

/// A text and a list three people have edited at once, and merged.
fn random(rng: &mut StdRng, encoding: TextEncoding) -> (AutoCommit, ObjId, ObjId) {
    let mut d = AutoCommit::new_with_encoding(encoding).with_actor(actor(1));
    let text = d.put_object(ROOT, "text", ObjType::Text).unwrap();
    let list = d.put_object(ROOT, "list", ObjType::List).unwrap();
    d.splice_text(&text, 0, 0, "one é two 😀 three").unwrap();
    for i in 0..6 {
        d.insert(&list, i, ScalarValue::counter(i as i64)).unwrap();
    }
    for round in 0..2 {
        let mut others = [2, 3].map(|n| d.fork().with_actor(actor(n)));
        for d in others.iter_mut().chain([&mut d]) {
            for _ in 0..rng.random_range(0..5) {
                edit(rng, d, (&text, &list), round == 0);
            }
        }
        for other in &mut others {
            d.merge(other).unwrap();
        }
    }
    (d, text, list)
}

/// Deletes as `splice_text` or `splice` does, by calls that each delete one
/// element.
fn one_by_one(d: &mut AutoCommit, obj: &ObjId, at: usize, del: usize, is_text: bool) {
    let mut deleted = 0;
    while deleted < del {
        let before = d.length(obj);
        match is_text {
            true => d.splice_text(obj, at, 1, "").unwrap(),
            false => drop(d.splice(obj, at, 1, std::iter::empty::<ScalarValue>())),
        }
        let step = before - d.length(obj);
        if step == 0 {
            break;
        }
        deleted += step;
    }
}

fn assert_same(a: &mut AutoCommit, b: &mut AutoCommit, (text, list): (&ObjId, &ObjId), n: u64) {
    assert_eq!(a.text(text).unwrap(), b.text(text).unwrap(), "{n}");
    assert_eq!(a.marks(text).unwrap(), b.marks(text).unwrap(), "{n}");
    for obj in [text, list] {
        assert_eq!(a.length(obj), b.length(obj), "{n}");
        for i in 0..a.length(obj) {
            let (x, y) = (a.get_all(obj, i).unwrap(), b.get_all(obj, i).unwrap());
            assert_eq!(x, y, "{n}, element {i}");
        }
    }
    assert_eq!(a.save(), b.save(), "{n}");
}

#[test]
fn many_deleted_at_once_are_as_one_by_one_and_roll_back() {
    let mut several = 0;
    for n in 0..1500 {
        let mut rng = StdRng::seed_from_u64(n);
        let encoding = ENCODINGS[n as usize % 4];
        let (mut at_once, text, list) = random(&mut rng, encoding);
        let objs = (&text, &list);
        let mut single = at_once.fork().with_actor(actor(1));
        let mut kept = at_once.fork().with_actor(actor(1));
        if rng.random_bool(0.3) {
            // with writes before it in the same transaction
            for d in [&mut at_once, &mut single] {
                d.splice_text(&text, 0, 0, "new").unwrap();
            }
        }
        for _ in 0..rng.random_range(1..4) {
            for (obj, is_text) in [(&text, true), (&list, false)] {
                let len = at_once.length(obj);
                let at = rng.random_range(0..=len);
                let del = rng.random_range(0..=len - at);
                several += u32::from(del > 2);
                match is_text {
                    true => at_once.splice_text(obj, at, del as isize, "").unwrap(),
                    false => {
                        let none = std::iter::empty::<ScalarValue>();
                        at_once.splice(obj, at, del as isize, none).unwrap()
                    }
                }
                one_by_one(&mut single, obj, at, del, is_text);
            }
        }
        if n % 3 == 0 {
            at_once.rollback();
            assert_same(&mut at_once, &mut kept, objs, n);
            // still sound to write to
            for d in [&mut at_once, &mut kept] {
                let mut same = StdRng::seed_from_u64(n);
                (0..4).for_each(|_| edit(&mut same, d, objs, true));
            }
            assert_same(&mut at_once, &mut kept, objs, n);
        } else {
            assert_same(&mut at_once, &mut single, objs, n);
            let mut loaded = AutoCommit::load(&at_once.save()).unwrap();
            assert_eq!(loaded.save(), at_once.save(), "{n}");
        }
    }
    assert!(several > 1000, "{several}");
}

/// So are those deleted from an older state, which doesn't show what was
/// written since.
#[test]
fn many_deleted_at_older_heads_are_as_one_by_one() {
    let mut several = 0;
    for n in 0..600 {
        let mut rng = StdRng::seed_from_u64(n);
        let encoding = ENCODINGS[n as usize % 4];
        let (mut at_once, text, list) = random(&mut rng, encoding);
        let objs = (&text, &list);
        let heads = at_once.get_heads();
        for _ in 0..rng.random_range(1..8) {
            edit(&mut rng, &mut at_once, objs, true);
        }
        let len = at_once.length(&text);
        let at = rng.random_range(0..=len);
        let del = rng.random_range(0..=len - at);
        at_once.splice_text(&text, at, del as isize, "").unwrap();
        at_once.commit();
        let mut single = at_once.fork().with_actor(actor(1));
        for d in [&mut at_once, &mut single] {
            d.isolate(&heads);
        }
        for _ in 0..rng.random_range(1..3) {
            let len = at_once.length(&text);
            let at = rng.random_range(0..=len);
            let del = rng.random_range(0..=len - at);
            several += u32::from(del > 2);
            at_once.splice_text(&text, at, del as isize, "").unwrap();
            one_by_one(&mut single, &text, at, del, true);
            let len = at_once.length(&list);
            let at = rng.random_range(0..=len);
            let del = rng.random_range(0..=len - at);
            let none = std::iter::empty::<ScalarValue>();
            at_once.splice(&list, at, del as isize, none).unwrap();
            one_by_one(&mut single, &list, at, del, false);
        }
        let (x, y) = (at_once.text(&text).unwrap(), single.text(&text).unwrap());
        assert_eq!(x, y, "{n}");
        for d in [&mut at_once, &mut single] {
            d.integrate();
        }
        assert_same(&mut at_once, &mut single, objs, n);
    }
    assert!(several > 400, "{several}");
}
