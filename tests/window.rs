use o3::data::bytes::write::{self, Scribe as _};

pub mod common;

#[test]
fn hold() {
    use o3::proof::outcome::Dearth;
    let mut bytes = [b'.'; 6];
    let mut out = write::Window::new(&mut bytes);
    out.put(b"p").expect("prefix");
    let head = out.hold().expect("one");
    out.put(b"ab").expect("body");
    let tail = out.hold().expect("one more");
    assert_eq!(out.hold::<2>(), Err(Dearth { need: 2, spare: 1 }));
    (*tail, *head) = (*b"]", *b"[");
    out.put(b"!").expect("the last");
    assert_eq!((out.count(), out.spare()), (6, 0));
    assert_eq!(out.hold::<0>(), Ok(&mut []));
    assert_eq!(&bytes, b"p[ab]!");
}

#[test]
fn walk() {
    use common::Dice;
    let mut dice = Dice::default();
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
