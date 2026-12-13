use std::{cell::Cell, num::NonZero, ptr};

use common::{
    Counted, Owner,
    depot::queue::{Fair, Wake},
};
use o3::{
    base::cell::region,
    depot::queue::pool::fair::credit::{Debit, Payloads, Pending, Receipt, Record, Refusal},
    mem::credit::fair,
};

pub mod common;

#[test]
fn charged_fifo() {
    region::Seed::scope(&mut (), |seed, ()| {
        let drops = Cell::new(Some(0));
        let pool = Payloads::new([0; 3], [2, 2, 8], [1, 2, 8]);
        let Fair(mut gate, mut issue, owner) =
            Fair::<_, Wake, Owner<'_>, fair::Bytes>::try_new(seed, 2, 2, pool).expect("lanes");
        let [a, b] = [0, 1].map(|i| owner.try_route(i).expect("route"));
        let [first, second] = [a, b].map(|route| {
            route
                .group::<0>()
                .expect("one")
                .reserve(&mut issue)
                .expect("free")
                .register(&mut gate, Record::new((), (), ()))
        });
        let amount = fair::Value::new(fair::Bytes::new(4));
        let [first_in, denied, retry] = [17, 42, 73].map(|value| Owner {
            drops: Counted(&drops),
            value,
        });
        let [local, shared] = [(0, 1), (2, 4)].map(|(axis, required)| {
            Some(Refusal::Backpressure {
                axis: fair::Axis::ALL[axis],
                required,
                available: 0,
            })
        });
        let mut address = ptr::null();
        let mut left = a.front(&mut gate).expect("first");
        left.parts()
            .expect("open")
            .2
            .try_vacant(amount, true, true)
            .expect("room")
            .try_insert(|out| {
                let value = out.insert(first_in);
                address = ptr::from_ref(&*value);
                Ok::<_, ()>(value)
            })
            .expect("published");
        assert_eq!(
            left.parts()
                .expect("open")
                .2
                .try_vacant(amount, true, true)
                .err(),
            local
        );
        let mut right = b.front(&mut gate).expect("second");
        let rejected = right
            .parts()
            .expect("open")
            .2
            .try_vacant(amount, true, true)
            .expect("last vacancy")
            .try_insert(|out| {
                drop(out.insert(denied));
                Err(19_u8)
            });
        assert_eq!(rejected, Err(19));
        assert_eq!(drops.get(), Some(1));
        assert_eq!(right.parts().expect("open").2.queued(), [0; 3]);

        let saved = Debit::try_new(&a, fair::Value::saved([0, 4])).expect("hold");
        assert_eq!(
            right
                .parts()
                .expect("open")
                .2
                .try_vacant(amount, true, true)
                .err(),
            shared
        );
        assert!(ptr::eq(saved.release(&owner).expect("dirty"), a.data()));
        assert!(ptr::eq(owner.header().advance().expect("ready"), b.data()));
        assert!(!owner.header().has_pending());
        right
            .parts()
            .expect("open")
            .2
            .try_vacant(amount, true, true)
            .expect("retry")
            .try_insert(|out| Ok::<_, ()>(out.insert(retry)))
            .expect("published");
        let _ = right.split().0.pop();
        let mut saved = Pending::from(second);
        let mut done =
            Receipt::finish(saved.occupied().expect("live"), &mut gate).expect("finished");
        let view = done.view();
        assert_eq!(view.queued(), [1, 1, 4]);
        assert_eq!(view.iter().next().expect("second").value, 73);

        let front = first.observe(&mut gate).2.front().expect("readable");
        assert!(ptr::eq(front.get(), address));
        let node = front.try_node::<true>().expect("retained");
        assert!(ptr::eq(node.get(), address));
        assert_eq!(a.data().0.get(), 1);
        let _ = a.front(&mut gate).expect("linked").split().0.pop();
        assert!(first.retire(&mut gate).complete().is_none());
        assert_eq!(done.observe().2.front().expect("second").discard(), 0);
        assert_eq!(drops.get(), Some(2));
        assert!(done.into_inner().retire(&mut gate).complete().is_some());
        let full = fair::Value::saved([2, 8]);
        assert!(Debit::try_new(&a, full).is_err());
        let (value, parts) = node.try_split().expect("split");
        drop(value);
        let bytes = parts
            .bytes
            .as_ref()
            .expect("bytes")
            .try_clone()
            .expect("share");
        drop(parts);
        assert!(owner.released(&mut gate).is_none());
        drop(bytes);
        assert_eq!(a.data().0.get(), 2);
        assert!(owner.released(&mut gate).expect("last").is_some());
        assert_eq!(drops.get(), Some(3));
        assert!(
            Debit::try_new(&a, full)
                .expect("restored")
                .release(&owner)
                .is_none()
        );
    });
}

#[test]
fn fair_payload() {
    region::Seed::scope(&mut (), |seed, ()| {
        let limit = [2, 6, 10];
        let pool = Payloads::new([0; 3], limit, limit);
        let Fair(mut gate, mut issue, owner) =
            Fair::<_, Wake, (), fair::Counted>::try_new(seed, 3, 3, pool).expect("lanes");
        let lanes = [0, 1, 2].map(|i| owner.try_route(i).expect("route"));
        let [a, b, c] = lanes;
        let receipts = lanes.map(|lane| {
            lane.group::<0>()
                .expect("one")
                .reserve(&mut issue)
                .expect("free")
                .register(&mut gate, Record::new((), (), ()))
        });
        let mut head = a.front(&mut gate).expect("first");
        for (values, bytes) in [(2, 4), (4, 6)] {
            let amount = fair::Counted::new(bytes, NonZero::new(values).expect("positive"));
            head.parts()
                .expect("open")
                .2
                .try_vacant(fair::Value::new(amount), true, true)
                .expect("capacity")
                .try_insert(|out| Ok::<_, ()>(out.insert(())))
                .expect("payload");
        }
        let excess = fair::Value::new(fair::Counted::new(11, NonZero::<u32>::MIN));
        assert_eq!(
            head.parts()
                .expect("open")
                .2
                .try_vacant(excess, true, true)
                .err(),
            Some(Refusal::Limit {
                axis: fair::Axis::ALL[2],
                current: 10,
                added: 11,
                limit: 10,
            })
        );
        assert_eq!(head.parts().expect("open").2.queued(), limit);
        let [first, second] = [(); 2].map(|()| {
            head.parts()
                .expect("open")
                .2
                .front()
                .expect("queued")
                .try_node::<false>()
                .expect("loan")
                .try_split()
                .expect("split")
                .1
        });
        assert_eq!(head.parts().expect("open").2.queued(), [0; 3]);
        let last = second
            .bytes
            .as_ref()
            .expect("edge")
            .try_clone()
            .expect("share");
        for (lane, amount) in [(a, [6, 0]), (b, [6, 0]), (c, [0, 10])] {
            let mut entry = lane.front(&mut gate).expect("entry");
            assert!(matches!(
                entry
                    .parts()
                    .expect("open")
                    .2
                    .try_charge(fair::Value::saved(amount), false, true),
                Err(Refusal::Backpressure { .. })
            ));
        }
        a.cancel_wait();
        let grants = owner.header();
        drop(first);
        assert!(!grants.has_pending());
        drop(second);
        assert!(grants.advance().is_none());
        assert!(ptr::eq(grants.advance().expect("values"), b.data()));
        let saved = Debit::try_new(&b, fair::Value::saved([6, 0])).expect("returned values");
        assert!(!grants.has_pending());
        drop(last);
        assert!(ptr::eq(grants.advance().expect("bytes"), c.data()));
        assert!(saved.release(&owner).is_none());
        let full = Debit::try_new(&b, fair::Value::saved([6, 10])).expect("all credit");
        assert!(full.release(&owner).is_none());
        for (lane, receipt) in lanes.into_iter().zip(receipts) {
            let _ = lane.front(&mut gate).expect("linked").split().0.pop();
            assert!(receipt.retire(&mut gate).complete().is_some());
        }
    });
}
