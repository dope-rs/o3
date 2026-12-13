pub mod common;

use std::{cell::Cell, pin::pin, ptr};

use common::{Order, depot::arena::slab::external::Pinned, mem::Expanded};
use o3::{
    base::{Either, cell::region::Seed},
    mem::slot::{Fork, Leaf, Left, Occupied, Product, Right, Sum},
};

type Tasks<'a> = Sum<Fork<Leaf<Order<'a>>, Fork<Leaf<Pinned<'a>>, Leaf<Order<'a>>>>>;

#[test]
fn replaces_arm() {
    let order = Cell::new(Some(0));
    let mut root = Sum::<Fork<Leaf<_>, Leaf<(Order<'_>, u8)>>>::new::<Left<()>>(Order(&order, 1));
    let Either::Left(mut first) = root.edit().ok().expect("live").split() else {
        unreachable!("first")
    };
    let address = ptr::from_mut(first.get_mut()).cast::<()>();
    let (held, empty) = first.take();
    let mut next = empty.insert::<Right<()>>((held, 9));
    assert_eq!(ptr::from_mut(next.get_mut()).cast::<()>(), address);
    let ((held, id), _) = next.take();
    assert_eq!((id, root.tag(), order.get()), (9, 0, Some(0)));
    drop(held);
    assert_eq!(order.get(), Some(1));
}

#[test]
fn owned_selection() {
    let drops = Cell::new(0);
    let order = Cell::new(Some(0));
    {
        let mut tasks = pin!(Tasks::new::<Right<Left<()>>>(Pinned::new(&drops)));
        for pending in [true, false] {
            let Either::Right(branch) = tasks.as_mut().select().expect("live").split() else {
                unreachable!("right")
            };
            let Either::Left(mut arm) = branch.split() else {
                unreachable!("child")
            };
            let value = arm.value();
            if pending {
                value.address.set(ptr::from_ref(value.as_ref().get_ref()));
                continue;
            }
            assert!(ptr::eq(value.address.get(), value.as_ref().get_ref()));
            arm.clear();
        }
        assert_eq!(drops.get(), 1);
        assert!(tasks.as_mut().select().is_none());

        tasks.set(Tasks::new::<Left<()>>(Order(&order, 1)));
        let Either::Left(head) = tasks.as_mut().select().expect("head").split() else {
            unreachable!("head")
        };
        let held = head.take();
        assert!(tasks.as_mut().select().is_none());
        tasks.set(Tasks::new::<Right<Right<()>>>(Order(&order, 2)));
        assert_eq!(order.get(), Some(0));
        drop(held);
    }
    assert_eq!(order.get(), Some(12));
}

#[test]
fn edits_products() {
    type Nested<'a, T, F> = Product<u16, u16, Product<(), u8, Order<'a>, T>, F>;
    type Small<'a> = Leaf<Nested<'a, u8, Order<'a>>>;
    type Tree<'a> = Fork<Fork<Small<'a>, Small<'a>>, Leaf<Nested<'a, Expanded, ()>>>;
    type Open = Left<Left<()>>;
    type Work = Left<Right<()>>;
    type Done = Right<()>;

    let order = Cell::new(Some(0));
    let mut root = Sum::<Tree<'_>>::default();
    for value in 0..=2 {
        let empty = root.edit().err().expect("empty");
        Seed::scope(&mut (), |seed, ()| {
            let (reserve, fields) = seed.split();
            let (outer, inner) = fields.split();
            let (mut space, reserve) = empty.reserve(reserve);
            let (_, tail, _) = space.place::<Open>(&reserve).fields(outer);
            drop(tail.insert(Order(&order, 1)));
            let (outer, inner) = inner.split();
            let (head, tail, join) = space.place::<Open>(&reserve).fields(outer);
            let (field, body, nested) = head.fields(inner);
            let nested = nested.insert((), 7, field.insert(Order(&order, 3)), body.insert(value));
            let product = join.insert(4, 5, nested, tail.insert(Order(&order, 2)));
            reserve.insert::<Open>(product);
        });
        let address = {
            let Either::Left(pair) = root.edit().ok().expect("active").split() else {
                unreachable!("pair")
            };
            let Either::Left(mut open) = pair.split() else {
                unreachable!("open")
            };
            let address = ptr::from_ref(&open.get_mut().head.head);
            open.retag::<Work>();
            address
        };
        assert_eq!(root.tag(), 2);
        let Either::Left(pair) = root.edit().ok().expect("active").split() else {
            unreachable!("pair")
        };
        let Either::Right(work) = pair.split() else {
            unreachable!("work")
        };
        Seed::scope(&mut (), |seed, ()| {
            let result = work.try_change::<Expanded, _, _, _>(seed);
            assert_eq!(order.get(), Some(12));
            match result {
                Err(rejected) => {
                    let (nested, error) = rejected.into_parts();
                    assert_eq!((value, nested.body, error), (0, 0, 9));
                    assert!(ptr::eq(&nested.head, address));
                }
                Ok((nested, publish)) if value == 1 => publish.insert::<Done>(nested),
                Ok((nested, _)) => drop(Occupied::<_>::from(nested)),
            }
        });
        if value == 1 {
            let Either::Right(done) = root.read().expect("published").split() else {
                unreachable!("done")
            };
            assert!(ptr::eq(&done.get().head.head, address));
            assert_eq!(done.get().head.body.0, [1; 64]);
            let Either::Right(done) = root.edit().ok().expect("active").split() else {
                unreachable!("done")
            };
            drop(done.withdraw());
        }
        assert_eq!(root.tag(), 0);
        assert_eq!(order.replace(Some(0)), Some(123));
    }
}
