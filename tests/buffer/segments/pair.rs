use std::convert::Infallible;

use o3::buffer::{
    raw::Scatter as _,
    segments::{
        raw::Data,
        scatter::{Member, Tail},
    },
};

#[test]
fn retained_pair() {
    let mut source = Data::<(), Infallible>::new(b"abc".as_slice().into());
    let part = Data::new(b"def".as_slice().into()).expect("body");
    Data::try_extend(&mut source, part).expect("chain");
    let (tail, length) = Tail::try_new(source.expect("source")).expect("bounded");
    assert_eq!(length.get(), 6);
    let mut later = Data::pair(&tail, &[], 4).expect("later");
    let mut earlier = Data::pair(&tail, b"p", 1).expect("earlier");
    assert!(Data::pair(&tail, &[], 6).is_none());
    assert_eq!(later.take_bytes(2).next().expect("tail").bytes(), b"ef");
    assert_eq!(earlier.remaining(), 6);
    assert!(
        earlier
            .take_bytes(6)
            .map(|part| part.bytes())
            .eq([b"p".as_slice(), b"bc", b"def"])
    );
    let data = Data::restore(tail);
    assert!((&data).into_iter().flatten().eq(b"abcdef"));
}
