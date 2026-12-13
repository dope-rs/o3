use o3::buffer::storage::text::{Fold, cut::Point};

#[test]
fn keeps_prefix() {
    let text = "ÉB:0042";
    assert!(Point::try_new(text, 1).is_none());
    assert!(Point::try_new(text, 9).is_none());
    let point = Point::try_new(text, 3).expect("complete host");
    assert!(Fold::try_bound::<7>(point).is_none());
    let lookup = Fold::try_bound::<8>(point).expect("exact bound");
    assert_eq!(lookup.prefix(), "ÉB");
    let folded = lookup.try_lower(42u16).expect("copy");
    assert_eq!(folded.prefix(), "Éb");
    assert_eq!(folded.as_str(), "Éb:0042");
    assert_eq!(folded.prefix().as_ptr(), folded.as_str().as_ptr());
    assert_eq!(*folded.data(), 42);

    let host = Fold::try_bound::<4>(Point::try_new("[AB]", 4).expect("no suffix"))
        .expect("whole host")
        .try_lower(80u16)
        .expect("copy");
    assert_eq!(host.prefix(), "[ab]");
}
