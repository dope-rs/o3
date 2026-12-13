use o3::base::cell::region;
use o3::depot::arena::linked::{self, fifo};

#[test]
fn publishes_selected() {
    region::Seed::scope(&mut (), |seed, ()| {
        let arena = linked::raw::Scope::try_new(2, seed).expect("two nodes");
        let mut first = fifo::Fifo::new();
        let mut second = fifo::Fifo::new();
        let held = arena.vacant().expect("pending");
        arena.vacant().expect("sibling").publish(1, &mut first);
        assert!(arena.vacant().is_none());
        assert_eq!(arena.queue(&mut first).pop_front(), Some(1));
        let canceled = arena.vacant().expect("retry");
        assert_eq!(arena.available(), 0);
        drop(canceled);
        held.publish(2, &mut second);
        arena.vacant().expect("refund").publish(3, &mut second);
        assert_eq!(second.len(), 2);
        assert_eq!(arena.queue(&mut second).pop_front(), Some(2));
        assert!(arena.queue(&mut second).front_entry().is_some());
        let mut front = arena.queue(&mut second).front_entry().expect("head");
        assert_eq!(*front.get_mut(), 3);
        front.discard();
        assert_eq!(arena.queue(&mut second).pop_front(), None);
        assert!(second.is_empty());
        assert_eq!(arena.available(), 2);
    });
}
