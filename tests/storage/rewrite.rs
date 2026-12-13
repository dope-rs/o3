use std::io::{self, Read as _};

use o3::buffer::write::consume::Rewrite;

#[test]
fn rewrites_consumed_input() -> io::Result<()> {
    let mut block = *b"!abcdefghij?";
    let mut bytes = &mut block[1..11];
    let mut output = Rewrite::new(&mut bytes);
    let mut start = [0; 6];
    output.read_exact(&mut start)?;
    assert_eq!(&start, b"abcdef");
    let mut source = b"ABCDEFG".as_slice();
    assert!(output.try_fill(7, &mut source).is_none());
    assert_eq!(source, b"ABCDEFG");
    output.try_fill(5, &mut source).expect("space")?;
    assert!(output.try_append(b"XX").is_err());
    assert_eq!(output.prefix(2).expect("prefix").as_ref(), b"AB");
    let prior = output.prefix(1).expect("first");
    assert_eq!(prior.as_ref(), b"A");
    Rewrite::discard(prior);
    output.try_append(b"ij").expect("freed space");
    let mut end = [0; 4];
    output.read_exact(&mut end)?;
    assert_eq!(&end, b"ghij");
    assert!(!output.has_input());
    let mut short = b"x".as_slice().chain(io::empty());
    let result = output.try_fill(2, &mut short).expect("space");
    assert_eq!(
        result.err().expect("short").kind(),
        io::ErrorKind::UnexpectedEof
    );
    output.commit();
    assert_eq!(bytes, b"BCDEij");
    assert_eq!((block[0], block[11]), (b'!', b'?'));
    let mut empty = vec![1];
    Rewrite::new(&mut empty).commit();
    assert!(empty.is_empty());
    Ok(())
}
