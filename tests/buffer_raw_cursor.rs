use std::{num::NonZero, ptr};

use o3::{
    buffer::{
        bytes::window::{Cursor, Snapshot},
        write::consume::{self, Consume},
    },
    mem::Rejected,
};

#[test]
fn advances_selected_source() -> Result<(), consume::Error> {
    let mut window =
        Snapshot::<8>::try_copy(b"saved", NonZero::new(8).expect("capacity")).expect("window");
    let saved = window.as_ref().as_ptr();
    let fresh = b"read";
    let mut cursor = Cursor::Borrowed((&mut window, fresh));
    let (input, error) = cursor.try_prefix(5).err().expect("short").into_parts();
    assert_eq!(error.into_parts(), (NonZero::new(5).expect("need"), 4));
    let rest: &mut Cursor<'_, '_, 8> = input.try_prefix(2).map_err(Rejected::discard)?.into();
    assert!(ptr::eq(rest.as_ref(), &fresh[2..]));
    assert_eq!(rest.consume_max(7), 2);
    assert_eq!(window.as_ref(), b"saved");
    let mut cursor = Cursor::Buffered(&mut window);
    cursor.try_consume(2)?;
    let error = cursor.try_consume(4).err().expect("short");
    assert_eq!(error.into_parts(), (NonZero::new(4).expect("need"), 3));
    assert_eq!(cursor.as_ref().as_ptr(), saved.wrapping_add(2));
    assert_eq!(cursor.consume_max(1), 1);
    assert_eq!(window.as_ref(), b"ed");
    Ok(())
}
