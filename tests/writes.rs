use o3::{
    data::bytes::write::{self, Scribe as _},
    proof::decimal,
};
use std::cell;

#[test]
fn retry() {
    use o3::proof::outcome::Dearth;
    let pieces: [&[u8]; 4] = [b"ab", b"", b"c", b"de"];
    let mut bytes = [b'.'; 5];
    let mut out = write::Window::new(&mut bytes);
    out.put(b"p").expect("prefix");
    assert_eq!(out.put(pieces), Err(Dearth { need: 5, spare: 4 }));
    assert_eq!(out.count(), 1);
    assert_eq!(&bytes, b"p....");
    let mut out = write::Window::new(&mut bytes);
    out.put(pieces).expect("all of the room");
    assert_eq!(out.count(), 5);
    assert_eq!(&bytes, b"abcde");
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
    use o3::data::bytes::write::Quote;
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
    let rows = Rows(cell::RefCell::new(String::new()), 5);
    assert_eq!(list(&rows, &mut out), Err(3));
}
