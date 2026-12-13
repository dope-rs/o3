pub mod common;

use common::buffer::Label;
use o3::buffer::storage::text::cut::{self, Edit, Error, Fill, Owner, Point};

#[test]
fn keeps_cuts() {
    type Plan = cut::Plan<1, b'/', Label>;
    assert_eq!(Point::before::<b'/', b'?', b'#'>("é?ß"), ("é", "?ß"));
    let text = "p+é:8/ß?q";
    for cuts in [[1, 1, 6, 9], [1, 3, 6, 9], [1, 4, 6, 8], [1, 4, 6, 12]] {
        assert!(matches!(
            Plan::try_copy(text, cuts, Edit::Keep),
            Err(Error::Boundary)
        ));
    }
    let owner = Plan::try_copy(text, [1, 4, 6, 9], Edit::Keep).expect("complete fields");
    assert_eq!(owner.first(), Some("p"));
    assert_eq!(owner.middle().split(), ("é", ":8"));
    assert_eq!(owner.tail().split(), ("/ß", "?q"));
    let copy = owner.try_clone().expect("copy");
    let changed = copy.try_middle("w", 1).expect("shorter middle");
    assert_eq!(changed.as_str(), "p+w/ß?q");
    assert_eq!(changed.body(), "ß");
    for (input, action, output) in [
        ("p+é:8/", Edit::Keep, "p+é:8/"),
        ("é:8", Edit::Wrap, "p+é:8/"),
        ("p+é:8?ß", Edit::Insert, "p+é:8/?ß"),
    ] {
        let mut text = String::with_capacity(output.len());
        text.push_str(input);
        let pointer = text.as_ptr();
        let cuts = [1, 4, 6, 7];
        let plan = Plan::try_new(text, cuts, action).expect("admitted edit");
        let result = plan.try_build().expect("in place");
        assert_eq!(result.as_str().as_ptr(), pointer);
        assert_eq!(result.as_str(), output);
        let copy = Plan::try_copy(input, cuts, action).expect("fresh copy");
        assert_eq!(copy.as_str(), output);
    }
}

#[test]
fn fills_exactly() {
    let suffix = Point::try_new("?q", 0).expect("only suffix");
    let owner = Owner::<1, b'/'>::try_new("ø", 2, suffix).expect("insert separator");
    assert_eq!(owner.as_str(), "ø/?q");
    let short = Fill::try_new(&owner, 2, "").expect("room");
    assert!(matches!(short.try_finish(), Err(Error::Length)));
    let mut fill = Fill::try_new(&owner, 4, "?λ").expect("room");
    assert_eq!(fill.try_push("long"), Err(Error::Length));
    fill.try_push("λ").expect("last");
    fill.try_push("").expect("empty");
    let result = fill.try_finish().expect("full");
    assert_eq!(result.as_str(), "ø//λ?λ");
    assert_eq!(result.tail().split(), ("//λ", "?λ"));
}
