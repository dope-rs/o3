use o3::claim;
use std::cell;

struct Debt<'a>(&'a cell::Cell<u32>);

impl claim::Annul<u32> for Debt<'_> {
    fn annul(self, live: u32) {
        self.0.set(self.0.get() + live);
    }
}

#[test]
fn once() {
    use o3::claim::Bond;
    let paid = cell::Cell::new(0);
    let mut bond = Bond::arm(3, Debt(&paid));
    *bond += 1;
    assert_eq!((*bond, paid.get()), (4, 0));
    let moved = Some(bond);
    assert_eq!(paid.get(), 0);
    drop(moved);
    assert_eq!(paid.get(), 4);
}
