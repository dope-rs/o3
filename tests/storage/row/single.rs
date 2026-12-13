use o3::buffer::storage::inline::{Field, Record};
use std::{num::NonZero, ptr};

#[test]
fn lends_native_records() {
    const WORD: usize = size_of::<usize>();
    let value = NonZero::new(0x102_u16).expect("value");
    let field = Field::new([7; WORD], value);
    let view = field.as_ref();
    assert_eq!(view.as_ptr(), ptr::from_ref(&field).cast());
    assert_eq!(&view[..WORD], &[7; WORD]);
    assert_eq!(&view[WORD..WORD + 2], &value.get().to_ne_bytes());
    assert_eq!(&view[WORD + 2..], &[0; WORD - 2]);

    let bytes = *b"data";
    for (record, used) in [
        (Record::new::<0>(bytes), 0),
        (Record::new::<2>(bytes), 2),
        (Record::new::<4>(bytes), 4),
    ] {
        let view = record.as_ref();
        assert_eq!(view.as_ptr(), ptr::from_ref(&record).cast());
        assert_eq!(view.as_ptr().align_offset(align_of::<usize>()), 0);
        assert_eq!(&view[..WORD], &(WORD + used).to_ne_bytes());
        assert_eq!(&view[WORD..], &bytes[..used]);
    }
}
