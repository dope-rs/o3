use std::{num::NonZero, ptr};

use common::depot::queue::{Fair, Wake};
use o3::{
    base::{cell::region, num::bounded},
    depot::{queue::pool::fair::credit, raw::Proof},
    mem::{credit::fair, rc},
};

pub mod common;

type Index = bounded::raw::U32<0, { u32::MAX / 2 - 1 }>;

#[test]
fn settle_resident() {
    let count = NonZero::<u32>::new(2).expect("two residents");
    let block = credit::Residents::<()>::try_new(count, ()).expect("memory");
    let [a, b] = [Index::exact::<0>(), Index::exact::<1>()]
        .map(|index| credit::Key::new(unsafe { Proof::initialized((&block, index)) }));
    let [empty, first] = [(a, [0, 0]), (b, [2, 7])].map(|(key, amount)| {
        credit::Payment::<_, _, _, true>::new(unsafe {
            Proof::initialized((key, fair::Value::new(amount)))
        })
    });
    let (owner, (values, bytes)) = empty.try_split().expect("empty payload");
    assert!(values.is_none() && bytes.is_none() && !owner.is_held() && owner.is_vacant());

    let (owner, (values, bytes)) = first.try_split().expect("sole payload");
    assert_eq!(owner.index().get(), 1);
    let bytes = bytes.expect("byte edge");
    let shared = bytes.try_clone().expect("byte clone");
    assert!(bytes.release().1.is_none());
    let (_, total) = values.expect("value edge").release();
    assert_eq!(total.expect("values").0.get(), 2);
    assert!(owner.is_held());
    assert_eq!(shared.release().1.expect("last byte").0.get(), 7);
    assert!(!owner.is_held());

    let [first, second] = [[2, 0], [3, 8]].map(|amount| {
        credit::Payment::<_, _, _, false>::new(unsafe {
            Proof::initialized((a, fair::Value::new(amount)))
        })
        .try_lease()
        .expect("charged node")
    });
    let ((values, bytes), release) = first.try_split().map_err(|(_, e)| e).expect("split");
    assert!(matches!(release, rc::Release::Shared));
    assert!(bytes.is_none());
    let ((other, bytes), release) = second.try_split().map_err(|(_, e)| e).expect("split");
    assert!(matches!(release, rc::Release::Last));
    assert!(values.expect("first values").release().1.is_none());
    let (row, total) = other.expect("second values").release();
    assert_eq!(row.index().get(), 0);
    assert_eq!(total.expect("combined values").0.get(), 5);
    let (_, total) = bytes.expect("bytes").release();
    assert_eq!(total.expect("combined bytes").0.get(), 8);
    assert!(!row.is_held());
    let reserved = credit::Payment::<_, _, _, false>::new(unsafe {
        Proof::initialized((a, fair::Value::new([1, 4])))
    });
    let loan = reserved.try_lease().expect("node");
    assert_eq!(loan.amount(), fair::Value::saved([1, 4]));
    assert!(matches!(loan.release(), rc::Release::Last));
    assert!(!row.is_held());
}

#[test]
fn deferred_release() {
    region::Seed::scope(&mut (), |seed, ()| {
        let pool = credit::Payloads::new([0; 3], [2, 2, 7], [1, 1, 7]);
        let Fair(mut gate, mut issue, owner) =
            Fair::<_, Wake, (), fair::Bytes>::try_new(seed, 2, 2, pool).expect("lanes");
        let [a, b] = [0, 1].map(|i| owner.try_route(i).expect("route"));
        let [first, second] = [(a, 7), (b, 0)].map(|(lane, bytes)| {
            let receipt = lane
                .group::<0>()
                .expect("one")
                .reserve(&mut issue)
                .expect("slot")
                .register(&mut gate, credit::Record::new((), (), ()));
            let mut head = lane.front(&mut gate).expect("head");
            head.parts()
                .expect("open")
                .2
                .try_vacant(fair::Value::new(fair::Bytes::new(bytes)), false, false)
                .expect("credit")
                .try_insert(|out| Ok::<_, ()>(out.insert(())))
                .expect("item");
            let _ = head.split().0.pop();
            receipt
        });
        let slot = second.ordinal();
        let (_, parts) = first
            .observe(&mut gate)
            .2
            .front()
            .expect("first")
            .try_hold()
            .expect("direct")
            .into_parts();
        let bytes = parts
            .bytes
            .as_ref()
            .expect("bytes")
            .try_clone()
            .expect("clone");
        let (_, loan) = second
            .observe(&mut gate)
            .2
            .front()
            .expect("second")
            .try_node::<false>()
            .expect("scalar")
            .into_parts();
        first.defer();
        second.defer();
        for _ in 0..2 {
            assert!(
                owner
                    .retiring(&mut gate)
                    .expect("retiring")
                    .complete()
                    .is_none()
            );
        }
        drop(parts);
        assert!(!owner.has_work());
        assert_eq!(a.data().0.get(), 0);
        drop(loan);
        drop(bytes);
        let returned = owner.released(&mut gate).expect("loan").expect("unlinked");
        assert!(ptr::eq(returned.installed().header(), owner.header()));
        assert!(ptr::eq(returned.data(), b.data()));
        let reused = b
            .group::<0>()
            .expect("one")
            .reserve(&mut issue)
            .expect("reusable")
            .register(&mut gate, credit::Record::new((), (), ()));
        assert_eq!(reused.ordinal(), slot);
        let returned = owner.released(&mut gate).expect("clone").expect("unlinked");
        assert!(ptr::eq(returned.data(), a.data()));
        assert_eq!([a, b].map(|lane| lane.data().0.get()), [1, 1]);
        assert!(!owner.has_work());
        let _ = b.front(&mut gate).expect("reused").split().0.pop();
        assert!(reused.retire(&mut gate).complete().is_some());
        let restored = credit::Debit::try_new(&a, fair::Value::saved([2, 7])).expect("full credit");
        assert!(restored.release(&owner).is_none());
    });
}
