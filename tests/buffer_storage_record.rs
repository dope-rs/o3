use o3::buffer::storage::inline::{Field, Record};
use std::{num::NonZero, ptr};

#[test]
fn joins_native_prefix() {
    const WORD: usize = size_of::<usize>();
    let value = NonZero::new(0x102_u16).expect("value");
    let bytes = *b"data";
    for (record, used) in [
        (Record::new::<0>(bytes), 0),
        (Record::new::<2>(bytes), 2),
        (Record::new::<4>(bytes), 4),
    ] {
        let field = Field::new([7; WORD], value);
        let len = WORD + used;
        assert_eq!(&record.as_ref()[..WORD], &len.to_ne_bytes());
        assert_eq!(&record.as_ref()[WORD..], &bytes[..used]);
        let joined = field.join(record);
        let view = joined.as_ref();
        assert_eq!(view.as_ptr(), ptr::from_ref(&joined).cast());
        assert_eq!(&view[..WORD], &[7; WORD]);
        assert_eq!(&view[WORD..WORD + 2], &value.get().to_ne_bytes());
        assert_eq!(&view[WORD + 2..2 * WORD], &[0; WORD - 2]);
        assert_eq!(&view[2 * WORD..], record.as_ref());
        let (field, taken) = joined.into_parts();
        assert_eq!(field.as_ref().len(), 2 * WORD);
        assert_eq!(field.into_value(), value);
        assert_eq!(taken.as_ref(), record.as_ref());
    }
}
