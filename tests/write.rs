use o3::{
    data::bytes::write::{self, Scribe as _},
    proof::{decimal, outcome},
};
use std::cell;

pub mod common;

#[test]
fn retry() {
    let pieces: [&[u8]; 4] = [b"ab", b"", b"c", b"de"];
    let mut bytes = [b'.'; 5];
    let mut out = write::Window::new(&mut bytes);
    out.put(b"p").expect("prefix");
    assert_eq!(out.put(pieces), Err(outcome::Dearth { need: 5, spare: 4 }));
    assert_eq!(out.count(), 1);
    assert_eq!(&bytes, b"p....");
    let mut out = write::Window::new(&mut bytes);
    out.put(pieces).expect("all of the room");
    assert_eq!(out.count(), 5);
    assert_eq!(&bytes, b"abcde");
}

#[test]
fn hold() {
    let mut bytes = [b'.'; 6];
    let mut out = write::Window::new(&mut bytes);
    out.put(b"p").expect("prefix");
    let head = out.hold().expect("one");
    out.put(b"ab").expect("body");
    let tail = out.hold().expect("one more");
    assert_eq!(out.hold::<2>(), Err(outcome::Dearth { need: 2, spare: 1 }));
    (*tail, *head) = (*b"]", *b"[");
    out.put(b"!").expect("the last");
    assert_eq!((out.count(), out.spare()), (6, 0));
    assert_eq!(out.hold::<0>(), Ok(&mut []));
    assert_eq!(&bytes, b"p[ab]!");
}

#[test]
fn walk() {
    let mut dice = common::Dice::default();
    let mut seen = [0; 4];
    for _ in 0..20_000 {
        let mut bytes = [b'.'; 48];
        let size = dice.below(41);
        let mut out = write::Window::new(&mut bytes[..size]);
        let (mut want, mut later) = (Vec::new(), Vec::new());
        for _ in 0..dice.below(16) {
            let piece = &dice.word().to_le_bytes()[..dice.below(9)];
            let spare = size - want.len();
            assert_eq!((out.count(), out.spare()), (want.len(), spare));
            let kind = if dice.below(3) == 0 {
                match out.hold::<3>() {
                    Ok(place) => {
                        later.push((want.len(), place));
                        want.extend([0; 3]);
                        0
                    }
                    Err(short) => {
                        assert_eq!((short.need, short.spare), (3, spare));
                        assert!(spare < 3);
                        1
                    }
                }
            } else {
                match out.put(piece) {
                    Ok(()) => {
                        want.extend(piece);
                        2
                    }
                    Err(short) => {
                        assert_eq!((short.need, short.spare), (piece.len(), spare));
                        assert!(spare < piece.len());
                        3
                    }
                }
            };
            seen[kind] += 1;
        }
        let count = out.count();
        for (at, place) in later {
            let [a, b, c, ..] = dice.word().to_le_bytes();
            *place = [a, b, c];
            want[at..][..3].copy_from_slice(place);
        }
        assert_eq!(bytes[..count], want);
        assert!(bytes[size..].iter().all(|byte| *byte == b'.'));
    }
    assert!(seen.iter().all(|seen| *seen > 1000), "{seen:?}");
}

/// pens on one place, one behind the other: those that are kept move its end, the others leave nothing
#[test]
fn over() {
    let mut dice = common::Dice::default();
    let mut seen = [0; 4];
    for _ in 0..20_000 {
        let (mut bytes, mut end) = ([b'.'; 48], 0);
        let size = dice.below(41);
        let mut want = Vec::new();
        for _ in 0..dice.below(12) {
            let word = dice.word().to_le_bytes();
            let (piece, later) = word.split_at(dice.below(9));
            let place = &mut bytes[..size][end as usize..];
            let kind = dice.below(2);
            let more = [piece, b"|", later].concat();
            let (is_kept, more) = if kind == 0 {
                let mut out = write::Window::over(place, &mut end);
                let done = out.put((piece, ("|", later)));
                let is_kept = dice.below(3) != 0;
                assert_eq!(out.count(), if done.is_ok() { more.len() } else { 0 });
                if is_kept {
                    out.keep();
                }
                (is_kept && done.is_ok(), more)
            } else {
                use o3::data::bytes::write::Spill;
                let mut text = Spill::over(place, &mut end);
                text.run((piece, ("|", later)));
                let count = dice.below(12);
                text.truncate(count);
                let more = more[..count.min(more.len())].to_vec();
                let done = text.finish();
                assert!(done == Ok(more.len()) || done == Err(more.clone()));
                (done.is_ok(), more)
            };
            seen[2 * kind + usize::from(is_kept)] += 1;
            want.extend(more.iter().filter(|_| is_kept));
            assert_eq!(bytes[..end as usize], want);
        }
        assert!(bytes[size..].iter().all(|byte| *byte == b'.'));
    }
    assert!(seen.iter().all(|seen| *seen > 1000), "{seen:?}");
}

#[test]
fn mixed() {
    use o3::data::bytes::write::Phrase as _;
    let value = decimal::Printer::new(-42i32);
    let text = (b"[", (&value, b"]"));
    let mut bytes = vec![b'#'];
    let Ok(()) = bytes.put(text);
    assert_eq!(&bytes, b"#[-42]");
    assert_eq!(1 + text.size(), bytes.len());
    let mut fixed = [0; 6];
    let mut out = write::Window::new(&mut fixed);
    out.put(b"#").expect("prefix");
    out.put(text).expect("exact fit");
    assert_eq!(out.spare(), 0);
    assert_eq!(fixed, *bytes);
}

#[test]
fn maybe() {
    let some = Some(("=", decimal::Printer::new(7u8)));
    let none = some.as_ref().and(None::<&str>);
    let mut bytes = Vec::new();
    bytes.put(("a", (none, (some, "b")))).expect("append");
    assert_eq!(bytes, b"a=7b");
}

#[test]
fn string() {
    use o3::data::bytes::json::Quote;
    let mut text = String::from("x");
    let Ok(()) = text.put((decimal::Printer::new(-3i32), ("é", Quote("\n"))));
    assert_eq!(text, "x-3é\"\\n\"");
}

struct Item;

trait Shape<F> {
    fn put(fields: F, out: &mut Vec<u8>);
}

impl Shape<(&&str, &u32)> for Item {
    fn put((name, count): (&&str, &u32), out: &mut Vec<u8>) {
        let count = decimal::Printer::new(*count);
        out.put((*name, (b"=", (count, b";")))).expect("row");
    }
}

struct Row<'a>(&'a str, u32);

impl<'s, 'a> write::Record for &'s Row<'a> {
    type Shape = Item;
    type Fields = (&'s &'a str, &'s u32);

    fn fields(self) -> Self::Fields {
        (&self.0, &self.1)
    }
}

trait Lent {
    fn lay(&self, out: &mut Vec<u8>);
}

type Fields<R> = <R as write::Record>::Fields;

impl<R> Lent for R
where
    for<'s> &'s R: write::Record<Shape: Shape<Fields<&'s R>>>,
{
    fn lay(&self, out: &mut Vec<u8>) {
        let fields = write::Record::fields(self);
        <&R as write::Record>::Shape::put(fields, out);
    }
}

struct Rows(cell::RefCell<String>, u32);
struct Walk<'a>(cell::RefMut<'a, String>, u32, u32);

impl write::Records for Rows {
    type Row<'r> = Row<'r>;
    type Error = u32;
    type Walk<'a> = Walk<'a>;

    fn walk(&self) -> Walk<'_> {
        Walk(self.0.borrow_mut(), 0, self.1)
    }

    fn least(&self) -> usize {
        self.1 as usize / 2
    }

    fn next<'r>(walk: &'r mut Walk<'_>) -> Option<Result<Row<'r>, u32>> {
        walk.1 += 1;
        if walk.1 > walk.2 {
            return None;
        }
        if walk.1 == 3 {
            return Some(Err(3));
        }
        walk.0.clear();
        walk.0.put(decimal::Printer::new(walk.1)).expect("text");
        Some(Ok(Row(&walk.0, walk.1)))
    }
}

fn list<R>(rows: &R, out: &mut Vec<u8>) -> Result<(), R::Error>
where
    R: write::Records,
    for<'r> R::Row<'r>: Lent,
{
    let mut walk = rows.walk();
    while let Some(row) = R::next(&mut walk) {
        row?.lay(out);
    }
    Ok(())
}

#[test]
fn records() {
    let mut out = Vec::new();
    let rows = Rows(cell::RefCell::new(String::new()), 2);
    assert_eq!(list(&rows, &mut out), Ok(()));
    assert_eq!(list(&rows, &mut out), Ok(()));
    assert_eq!(out, b"1=1;2=2;1=1;2=2;");
    for (count, least) in [(2, 1), (1, 0)] {
        use write::Records as _;
        let rows = Rows(cell::RefCell::new(String::new()), count);
        out.clear();
        assert_eq!((rows.least(), list(&rows, &mut out)), (least, Ok(())));
        assert_eq!(out.len(), 4 * count as usize);
    }
    let rows = Rows(cell::RefCell::new(String::new()), 5);
    assert_eq!(list(&rows, &mut out), Err(3));
}
