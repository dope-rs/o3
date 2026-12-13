use o3::buffer::{
    bytes::bounded::{Suffix, Value},
    storage::inline,
    write::{
        Commit, Sink as _,
        raw::{Grant, Pad as _},
    },
};

#[test]
fn publishes_owned_grant() {
    let bytes = b"old prefix".to_vec();
    let address = bytes.as_ptr();
    let mut grant = Grant::try_new(bytes, 5).expect("reuse allocation");
    grant.spare().write_slice(b"skip").expect("abandoned");
    let mut first = grant.spare();
    first.write_slice(b"new").expect("first");
    Commit::commit(first);
    let mut last = grant.spare();
    assert_eq!(last.remaining(), 2);
    assert!(last.write_slice(b"bad").is_err());
    last.write_slice(b"er").expect("last");
    Commit::commit(last);
    let bytes = grant.into_inner().into_inner();
    assert_eq!(bytes, b"newer");
    assert_eq!(bytes.as_ptr(), address);

    let pair = Grant::pair(Value::from(b"tag"), Value::from(b"body"));
    assert_eq!(pair.width(), 7);
    let joined = pair
        .try_write(Vec::new())
        .expect("exact growth")
        .into_inner();
    assert_eq!(joined, b"tagbody");
    assert_eq!(joined.capacity(), 7);
    let pair = Grant::pair(Value::from(b""), Value::from(b"body"));
    let reused = pair.try_write(joined).expect("reuse allocation");
    assert_eq!(reused.as_ref(), b"body");
}

#[test]
fn retains_inner_bound() {
    let mut grant = Grant::try_new(Vec::new(), 7).expect("reserve");
    let mut prefix = grant.spare();
    prefix.write_slice(b"aad").expect("prefix");
    Commit::commit(prefix);
    let base = grant.as_ref().as_ptr();
    let (required, room) = Suffix::<_, 3>::try_start(&mut grant)
        .err()
        .expect("suffix too large")
        .into_parts();
    assert_eq!((required.get(), room), (4, 3));
    let mut body = Suffix::<_, 4>::try_start(&mut grant).expect("body");
    body.spare().write_slice(b"skip").expect("abandon");
    assert!(body.view().as_slice().is_empty());
    let mut header = body.spare();
    header.write_slice(b"hi").expect("header");
    Commit::commit(header);
    assert_eq!(body.storage(), b"aadhi");
    let mut tag = body.spare();
    tag.write_slice(b"!?").expect("tag");
    Commit::commit(tag);
    assert_eq!(body.view().as_slice().as_ptr(), base.wrapping_add(3));
    let image = inline::Bytes::<4>::from(body.view());
    let mut bytes = grant.into_inner();
    bytes.as_mut()[2] = b'T';
    let suffix = Suffix::try_bounded(bytes, 2).expect("skip prefix");
    assert_eq!(image.as_ref(), b"hi!?");
    assert_eq!(suffix.as_ref(), b"Thi!?");

    let mut grant = Grant::try_new(suffix.into_inner().into_storage(), 4).expect("recycle");
    let mut prefix = grant.spare();
    prefix.try_pad(0, 2).expect("pad");
    prefix.as_mut_slice().copy_from_slice(b"ok");
    Commit::commit(prefix);
    let (grant, error) = Value::try_from((grant, b"bad")).err().expect("refused");
    let (required, room) = error.into_parts();
    assert_eq!((required.get(), room), (3, 2));
    let bytes = Value::try_from((grant, b"!?")).ok().expect("publish");
    assert_eq!(bytes.as_ref(), b"ok!?");
    assert_eq!(bytes.as_ref().as_ptr(), base);
}
