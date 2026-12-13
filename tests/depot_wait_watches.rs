use o3::{
    depot::queue::links::wait::{Inbox, Lane, Publisher, Refused, Watch},
    mem::slot::Batch,
};
use std::{pin::pin, ptr::NonNull, task::Poll};

type Jobs<'q> = Batch<u8, u8, Watch<'q, Poll<()>, u8>, 3, Inbox<Poll<()>, u8>>;

#[test]
fn revokes_before_reuse() {
    let first = Publisher::default();
    let second = Publisher::default();
    let mut batch = pin!(Jobs::default());
    batch.as_ref().context().arm(7);
    let mut middle = NonNull::dangling();
    for (job, alarm) in [(1, Poll::Pending), (2, Poll::Pending), (3, Poll::Ready(()))] {
        let mut active = batch.as_mut().try_start(job, Some(alarm)).expect("job");
        let (_, node) = active.parts();
        if job == 2 {
            middle = NonNull::from(node.get_ref());
        }
        node.park(Lane::First);
    }
    let mut active = batch.as_mut().select(middle).expect("middle");
    active.parts().1.unwatch();
    active.finish(2);
    let mut head = batch.as_mut().waiting(Lane::First).expect("waiting");
    assert_eq!(*head.parts().0, 1);
    let mut retry = batch.as_mut().waiting(Lane::First).expect("retry");
    retry.parts().1.park(Lane::Second);
    let mut last = batch.as_mut().waiting(Lane::First).expect("last");
    let (_, node) = last.parts();
    assert_eq!(node.alarm(Poll::is_ready), Some(true));
    node.try_watch(&second).expect("watch");
    let mut head = batch.as_mut().waiting(Lane::Second).expect("second");
    assert_eq!(head.parts().1.try_watch(&second), Err(Refused::Occupied));
    let mut head = batch.as_mut().waiting(Lane::Second).expect("retained");
    head.parts().1.try_watch(&first).expect("first");
    assert_eq!(second.publish(Clone::clone), Some(7));
    assert_eq!(first.publish(Clone::clone), None);
    assert_eq!(second.publish(Clone::clone), None);
    for (job, expired) in [(3, true), (1, false)] {
        let (mut active, late) = batch.as_mut().published().expect("published");
        let (entry, node) = active.parts();
        assert_eq!((*entry, late), (job, expired));
        node.finish();
        active.finish(job);
    }
    assert!(batch.as_mut().published().is_none());
    assert!(batch.as_mut().front().is_none());
    assert!(batch.as_mut().front().is_none());
    assert_eq!(batch.as_mut().take(), Some([1, 2, 3]));

    let mut old = Box::pin(Jobs::default());
    let mut next = pin!(Jobs::default());
    old.as_mut()
        .try_start(4, Some(Poll::Pending))
        .expect("old")
        .parts()
        .1
        .try_watch(&first)
        .expect("old");
    let mut new = next
        .as_mut()
        .try_start(5, Some(Poll::Ready(())))
        .expect("new");
    let wake = first.publish(|alarm| {
        drop(old);
        new.parts().1.try_watch(&first).expect("reused");
        *alarm
    });
    assert_eq!(wake, None);
    assert!(next.as_mut().published().is_none());
    next.as_mut().cancel(|_, node| node.finish());
    assert_eq!(first.publish(Clone::clone), None);
}
