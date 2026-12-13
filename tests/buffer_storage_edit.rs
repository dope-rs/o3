use o3::buffer::{
    storage::{Owned, Padded, Suffix},
    write::{Sink as _, consume},
};

#[test]
fn deferred_suffix() {
    let mut owner = Owned::try_with(7).expect("capacity");
    owner.write_slice(b"head").expect("prefix");
    let ptr = owner.as_ptr();
    let ((owner, bytes), error) = Suffix::try_new(owner, b"ab\r\n")
        .err()
        .expect("must admit the terminator too")
        .into_parts();
    assert_eq!(Err(error), consume::Error::check(4, 3));
    assert_eq!(bytes, b"ab\r\n");
    let (owner, bytes) = Suffix::try_new(owner, b"x\r\n").expect("fits").cancel();
    assert_eq!(owner.as_ref(), b"head");
    let owner = Suffix::try_new(owner, bytes).expect("retry").commit::<2>();
    assert_eq!(owner.as_ref(), b"headx");
    let owner = Suffix::try_new(owner, b"\r").expect("prefix").commit::<0>();
    assert_eq!(owner.as_ref(), b"headx\r");
    let owner = Suffix::try_new(owner, b"\n").expect("split").commit::<2>();
    assert_eq!(owner.as_ref(), b"headx");
    assert_eq!(owner.as_ptr(), ptr);
    let owner = Suffix::try_new(owner, b"").expect("empty").commit::<6>();
    assert!(owner.is_empty());
}

#[test]
fn padded_replacement() {
    let mut owner = Owned::try_with(13).expect("capacity");
    owner.write_slice(b"0abcdefgh").expect("prefix");
    let ptr = owner.as_ptr();
    type Edit<'a> = Padded<'a, 1, 2, 1>;
    assert_eq!(
        Edit::try_new(&mut owner, u32::MAX, 1).err(),
        consume::Error::check(u32::MAX as usize + 1, 9).err()
    );
    let _ = Edit::try_new(&mut owner, 1, 0).expect("abandon");
    assert_eq!(owner.as_ref(), b"0abcdefgh");
    let edit = Edit::try_new(&mut owner, 1, 0).expect("insertion");
    assert_eq!(edit.commit(b"[", b"xy", b' ', b"]"), 4);
    assert_eq!(owner.as_ref(), b"0[xy]abcdefgh");
    let edit = Edit::try_new(&mut owner, 1, 6).expect("in place");
    assert_eq!(edit.commit(b"(", b"zt", b'.', b")"), 0);
    assert_eq!(
        Edit::try_new(&mut owner, 1, 3).err(),
        consume::Error::check(1, 0).err()
    );
    assert_eq!(owner.as_ref(), b"0(zt..)cdefgh");
    assert_eq!(owner.as_ptr(), ptr);
}
