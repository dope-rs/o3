use o3::buffer::{bytes::bounded::Text, storage::text::packed::Inline};

#[test]
fn changes_inline_text() {
    let mut slot = Inline::<255>::EMPTY;
    assert_eq!(slot.as_str(), "");
    let bytes = [b'x'; 255];
    let full = str::from_utf8(&bytes).expect("ASCII");
    slot.assign(Text::try_str(full).expect("maximum"));
    let address = slot.as_str().as_ptr();
    assert_eq!(slot.as_str(), full);
    slot.assign(Text::<127>::try_str("水").expect("scalar").widen());
    assert_eq!(Text::from(&slot).as_str(), "水");
    assert_eq!(slot.as_str().as_ptr(), address);
    slot.assign(Text::try_str("").expect("empty"));
    assert_eq!(slot.as_str(), "");
}
