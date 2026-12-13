use o3::depot::array::copy::Selected;

#[test]
fn selected_prefix() {
    let mut rows = Selected::<&str, bool, 5>::default();
    rows.reserve_min::<str>(false);
    assert!(rows.selected().is_none());
    for (tag, values) in [(false, &["d", "b", "b", "z"][..]), (true, &["a"])] {
        for &value in values {
            rows.vacancy().expect("room").insert(value);
        }
        rows.reserve_min::<str>(tag);
    }
    let (tag, value) = rows.selected_mut().expect("minimum");
    assert!(!*tag);
    (*tag, *value) = (true, "q");
    let mut scan = rows.sift();
    for expected in ["d", "q", "b", "z", "a"] {
        let row = scan.row().expect("prefix");
        assert_eq!((*row.get(), row.is_selected()), (expected, expected == "q"));
        if expected != "d" {
            row.keep();
        }
    }
    assert!(scan.row().is_none());
    drop(scan);
    assert_eq!(rows.selected(), Some((true, &"q")));
    rows.remove();
    assert_eq!(rows.as_slice(), ["b", "z", "a"]);
    assert!(rows.selected().is_none());
    rows.reserve_min::<str>(false);
    rows.deselect();
    assert!(rows.selected().is_none());
    rows.reserve_min::<str>(true);
    rows.sift().row().expect("first").keep();
    assert_eq!(rows.as_slice(), ["b"]);
    assert!(rows.selected().is_none());
    rows.reserve_min::<str>(false);
    assert!(rows.sift().row().expect("last").is_selected());
    assert!(rows.as_slice().is_empty());
    assert!(rows.selected().is_none());
}
