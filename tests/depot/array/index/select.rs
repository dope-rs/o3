use o3::depot::array::Selected;

#[test]
fn selected_fields() {
    let mut rows = Selected::<_, 3>::default();
    assert_eq!(rows.select(Some(2)), Some(2));
    rows.pending().expect("third").insert("last", true);
    assert_eq!(rows.select(Some(2)), None);
    assert!(rows.pending().is_none());
    assert_eq!(rows.select(Some(1)), Some(1));
    rows.pending().expect("middle").insert("same", true);
    assert_eq!(rows.select(Some(0)), Some(0));
    let _ = rows.pending().expect("abandon");
    assert_eq!(rows.retained(), 2);
    assert_eq!(rows.select(Some(0)), Some(0));
    rows.pending().expect("first").insert("scalar", false);
    assert_eq!(rows[0].retained, 2);
    assert_eq!(rows[1].retained, 1);
    assert_eq!(rows[1].value, Some("same"));
    assert_eq!(rows[2].value, Some("last"));
    assert_eq!(rows.retained(), 2);
    rows.edit()[0].value = None;
    assert_eq!(rows.select(Some(0)), Some(0));
    assert_eq!(rows.select(None), None);
    assert!(rows.pending().is_none());
    assert_eq!(rows.select(Some(0)), Some(0));
    rows.edit().pop();
    assert!(rows.pending().is_none());
    assert_eq!(rows.select(Some(2)), None);
    assert_eq!(rows.select(Some(0)), Some(0));
    rows.pending().expect("reuse").insert("fresh", true);
    assert_eq!(rows.retained(), 1);
    assert_eq!(rows[0].value, Some("fresh"));
}
