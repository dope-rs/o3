pub mod common;

use common::{Order, depot::arena::slab::external::Pinned};
use o3::mem::slot::Batch;
use std::{cell::Cell, pin::pin, ptr};

#[test]
fn retires_jobs() {
    let jobs = [const { Cell::new(0) }; 3];
    let notices = [const { Cell::new(0) }; 3];
    let order = Cell::new(Some(0));
    {
        let mut batch = pin!(Batch::<_, _, _, 3>::default());
        let mut last = ptr::NonNull::dangling();
        for (job, notice) in jobs.iter().zip(&notices) {
            let mut running = batch
                .as_mut()
                .try_submit(Pinned::new(job), Pinned::new(notice))
                .ok()
                .expect("running");
            let (job, notice) = running.parts();
            job.address.set(ptr::from_ref(job.as_ref().get_ref()));
            last = ptr::NonNull::from(notice.get_ref());
            notice.address.set(last.as_ptr());
        }
        let foreign = pin!(Pinned::new(&notices[0]));
        let other = ptr::NonNull::from(foreign.as_ref().get_ref());
        foreign.address.set(other.as_ptr());
        assert!(batch.as_mut().select(other).is_none());
        let job = batch.as_mut().select(last).expect("last");
        job.finish(Order(&order, 3));
        assert!(batch.as_mut().select(last).is_none());
        assert!(batch.as_mut().take().is_none());
        for ordinal in 1..=2 {
            let job = batch.as_mut().front().expect("front");
            job.finish(Order(&order, ordinal));
        }
        assert!(batch.as_mut().front().is_none());
        assert!(batch.is_complete());
        let result = batch.as_mut().take().expect("complete");
        assert!(batch.as_mut().take().is_none());
        assert_eq!(order.get(), Some(0));
        drop(result);
        assert_eq!(order.get(), Some(123));
    }
    assert_eq!(jobs.map(Cell::into_inner), [1; 3]);
    assert_eq!(notices.map(Cell::into_inner), [2, 1, 1]);

    order.set(Some(0));
    {
        let mut batch = pin!(Batch::<_, _, _, 4>::default());
        for number in 1..=3 {
            let job = batch
                .as_mut()
                .try_submit(Order(&order, number), Order(&order, number + 6))
                .expect("job");
            if number != 2 {
                job.finish(Order(&order, number + 3));
            }
        }
        assert_eq!(order.get(), Some(13));
        batch.as_mut().cancel(|job, notice| {
            assert_eq!((job.1, notice.1), (2, 8));
            assert_eq!(order.get(), Some(134));
        });
        assert_eq!(order.get(), Some(13426));
        assert!(batch.as_mut().take().is_none());
    }
    assert_eq!(order.get(), Some(13426789));

    let mut zero = pin!(Batch::<(), (), (), 0>::default());
    assert_eq!(zero.as_mut().take(), Some([]));
    assert!(zero.as_mut().take().is_none());
    let mut unit = pin!(Batch::<(), (), (), 1>::default());
    unit.as_mut().try_submit((), ()).expect("unit").finish(());
    assert_eq!(unit.as_mut().take(), Some([()]));
}
