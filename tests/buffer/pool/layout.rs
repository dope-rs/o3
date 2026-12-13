use o3::buffer::pool::{Fixed, Layout, LayoutError, Width};

fn checked<const SLOTS: usize, const CAP: usize>() -> Result<Layout, LayoutError> {
    let expected = const { Layout::new(SLOTS, CAP) };
    assert_eq!(Layout::new(std::hint::black_box(SLOTS), CAP), expected);
    expected
}

#[test]
fn layouts_match() {
    const MAX: usize = u32::MAX as usize;
    assert!(checked::<0, 1>().is_ok());
    assert!(checked::<MAX, 1>().is_ok());
    assert_eq!(
        checked::<{ usize::MAX }, 0>(),
        Err(LayoutError::SlotsTooWide)
    );
    assert_eq!(checked::<1, 0>(), Err(LayoutError::ZeroCapacity));
    assert_eq!(checked::<0, { usize::MAX }>(), Err(LayoutError::CapTooWide));
    assert!(matches!(
        checked::<MAX, MAX>(),
        Err(LayoutError::PlainArray { .. })
    ));
    assert!(checked::<2_147_483_644, MAX>().is_ok());
    assert_eq!(
        checked::<2_147_483_645, MAX>(),
        Err(LayoutError::PlainData {
            slots: 2_147_483_645,
            capacity: u32::MAX
        })
    );
    const FIXED: Fixed<5, 17> = Fixed::new();
    let layout = checked::<5, 17>().expect("layout");
    assert_eq!(Fixed::<5, 17>::LAYOUT, layout);
    assert_eq!(Layout::from(FIXED), layout);
    assert_eq!(Layout::from(Width::<17>::new(5).expect("width")), layout);
}
