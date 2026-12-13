pub mod common;

use common::{alloc::system::Tracker, buffer::PageError};
use o3::{
    base::Either,
    buffer::{
        hold::ranges::Error,
        segments::raw::{Data, Partition},
        storage,
        write::Sink as _,
    },
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn partitions_page() -> Result<(), PageError> {
    let mut plan = Partition::default();
    let mut single = [(0, 0)];
    let mut page = storage::Owned::try_with(4).expect("page");
    assert!(matches!(
        plan.try_bind(&mut page, &mut single),
        Err(Error::Order {
            start: 0,
            end: 0,
            ..
        })
    ));
    page.write_slice(b"flat").expect("write");
    let address = page.as_ref().as_ptr();
    let whole = plan.try_bind(&mut page, &mut single)?;
    let input = Tracker::assert_idle(|| Data::try_page::<_, PageError>(&mut None, whole))?;
    let ((None, Either::Left(run)), _) = input.into_parts() else {
        unreachable!("flat")
    };
    assert_eq!(run.as_ref().as_ptr(), address);
    assert_eq!(run.as_ref(), b"flat");

    let mut spare = Vec::new();
    Tracker::assert_idle(|| plan.try_push::<PageError>(2, &mut spare))?;
    plan.try_push::<PageError>(2, &mut spare)?;
    assert_eq!(plan.count(), 1);
    let bytes = storage::Shared::try_copy(b"ab").expect("inline");
    let one = Tracker::assert_idle(|| plan.try_retain::<PageError>(bytes))?.expect("one");
    assert_eq!(one.contiguous(), Some(&b"ab"[..]));
    assert!(matches!(
        plan.try_push::<PageError>(1, &mut spare),
        Err(PageError::Ranges(Error::Order {
            index: 1,
            start: 2,
            end: 1
        }))
    ));
    assert!(matches!(
        Tracker::fail_after(0, || plan.try_push::<PageError>(3, &mut spare)),
        Err(PageError::Reserve(_))
    ));

    spare = vec![(7, 0); 3];
    let cached = spare.as_ptr();
    Tracker::assert_idle(|| plan.try_push::<PageError>(3, &mut spare))?;
    plan.try_push::<PageError>(4, &mut spare)?;
    let mut page = storage::Owned::try_with(4).expect("page");
    page.write_slice(b"abc").expect("short");
    assert!(matches!(
        plan.try_bind(&mut page, &mut single),
        Err(Error::Length {
            expected: 3,
            actual: 4
        })
    ));
    page.write_byte(b'd').expect("last");
    let selected = plan.try_bind(&mut page, &mut single)?;
    let input = Data::try_page::<_, PageError>(&mut None, selected)?;
    let ((None, Either::Right(group)), _) = input.into_parts() else {
        unreachable!("group")
    };
    let (owner, spans) = group.into_parts();
    let (first, rest) = spans.split_first();
    assert_eq!(owner.source().as_ref(), b"abcd");
    assert_eq!((*first, rest), ((0, 2), &[(2, 3), (3, 4)][..]));
    let bytes = storage::Shared::try_copy(b"wxyz").expect("retain");
    let retained = plan.try_retain::<PageError>(bytes)?.expect("many");
    plan.clear(&mut spare);
    assert!(spare.is_empty());
    assert_eq!(spare.as_ptr(), cached);
    assert_eq!(plan.count(), 0);
    assert!(retained.into_iter().eq([&b"wx"[..], b"y", b"z"]));
    Ok(())
}
