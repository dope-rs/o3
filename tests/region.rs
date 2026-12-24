use o3::proof::region;
use std::{cell, mem};

struct Add(u32);

impl region::Enter<u32> for Add {
    type Bed<'d> = Option<&'d mut u32>;
    type Payout = u32;

    fn run<'d>(
        self,
        seed: region::Sprout<'d, ()>,
        root: &'d mut u32,
        bed: &'d mut Self::Bed<'d>,
    ) -> u32
    where
        Self: 'd,
    {
        let (_one, rest) = seed.split();
        let (_two, _three) = rest.split();
        let held = bed.insert(root);
        **held += self.0;
        **held
    }
}

#[test]
fn enter() {
    let mut root = 4;
    assert_eq!(region::Sprout::enter(&mut root, Add(5)), 9);
    assert_eq!(root, 9);
}

struct Twist;

struct Spoke<'d> {
    peer: cell::Cell<Option<&'d Spoke<'d>>>,
    drops: &'d cell::Cell<u32>,
}

impl Drop for Spoke<'_> {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
    }
}

impl region::Enter<cell::Cell<u32>> for Twist {
    type Bed<'d> = [mem::MaybeUninit<Spoke<'d>>; 2];
    type Payout = bool;

    fn run<'d>(
        self,
        _: region::Sprout<'d, ()>,
        drops: &'d mut cell::Cell<u32>,
        [left, right]: &'d mut Self::Bed<'d>,
    ) -> bool
    where
        Self: 'd,
    {
        use std::ptr::eq;
        let drops: &'d cell::Cell<u32> = drops;
        let left: &'d Spoke<'d> = left.write(Spoke {
            peer: cell::Cell::new(None),
            drops,
        });
        let right: &'d Spoke<'d> = right.write(Spoke {
            peer: cell::Cell::new(Some(left)),
            drops,
        });
        left.peer.set(Some(right));
        let back = left.peer.get().and_then(|peer| peer.peer.get());
        back.is_some_and(|first| eq(first, left))
    }
}

#[test]
fn linked() {
    let mut drops = cell::Cell::new(0);
    assert!(region::Sprout::enter(&mut drops, Twist));
    assert_eq!(drops.get(), 0);
}
