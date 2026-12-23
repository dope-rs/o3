#[test]
fn words() {
    use o3::store::zero::Zeroed;
    use std::cell::Cell;

    let bytes = <[[u8; size_of::<u32>()]; 2]>::ZERO;
    assert_eq!(bytes.map(u32::from_ne_bytes), [0; 2]);
    let cells = <[Cell<u64>; 2]>::ZERO;
    cells[0].set(1);
    assert_eq!(cells[1].get(), 0);
}
