pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, hint, mem::MaybeUninit, num::NonZero, ops::ControlFlow, pin::Pin};

use common::{
    alloc::system::Tracker,
    buffer::{
        domain::Capacity,
        provided::Error,
        provided::{
            Item,
            scope::{Context, Scoped as _},
        },
    },
};
use o3::buffer::{
    self,
    bytes::scope,
    hold::{self, limits::Bound, raw::Retain},
    resident,
    storage::{
        self,
        provided::{self, Frozen as _, Mutable as _, account, native},
    },
};
use o3::mem::slot;

#[test]
fn native_returns() -> Result<(), Error> {
    use common::buffer::provided::Native;
    use o3::{base::cell::region, mem::slot};
    use std::{cell::UnsafeCell, mem::MaybeUninit};

    let mut arena = native::raw::Arena::try_allocate(NonZero::<u16>::MIN.saturating_add(1))
        .map_err(Error::Allocation)?
        .initialize(Native([
            UnsafeCell::new(*b"abcd"),
            UnsafeCell::new(*b"wxyz"),
        ]));
    let mut domain = resident::Domain::new();
    let mut state = (&mut arena, &mut domain);
    let result = region::Seed::scope(&mut state, |seed, (arena, domain)| {
        let budget = domain.try_budget(8, seed).map_err(Error::Budget)?;
        // SAFETY: this test owns both cells and all native tokens in this generation.
        let root = unsafe { arena.enter(2) };
        assert!(matches!(unsafe { root.select(2) }, Err(error) if error.index == 2));
        let mut first = MaybeUninit::uninit();
        let mut second = MaybeUninit::uninit();
        // SAFETY: the same native owner transfers each distinct BID exactly once.
        let pending = unsafe { root.select(0) }.map_err(Error::NativeIndex)?;
        let pending = match unsafe { pending.publish(5, slot::Vacant::new(&mut first)) } {
            Err((pending, error)) => {
                assert_eq!((error.projected(), error.resident()), (5, 4));
                pending
            }
            Ok(_) => return Err(Error::SlotEmpty),
        };
        assert!(!root.is_full());
        assert!(!root.has_returned());
        // SAFETY: retry retains the same original packet BID and initialized prefix.
        let first = unsafe { pending.publish(3, slot::Vacant::new(&mut first)) }
            .map_err(|(_, error)| Error::Projection(error))?;
        let first = first.into_inner().bill::<provided::raw::Paid<()>>().into_shared();
        let held = first.try_account(budget).map_err(Error::Account)?;
        let shared = storage::Shared::<resident::State<'_>>::from(held);
        assert_eq!(shared.as_ref(), b"abc");
        assert_eq!(budget.resident(), 4);
        // SAFETY: the second completion transfers the other original cell.
        let pending = unsafe { root.select(1) }.map_err(Error::NativeIndex)?;
        let second = unsafe { pending.publish(4, slot::Vacant::new(&mut second)) }
            .map_err(|(_, error)| Error::Projection(error))?;
        let second = second.into_inner().bill::<provided::raw::Paid<()>>().into_shared();
        let other = storage::Shared::<resident::State<'_>>::from(
            second.try_account(budget).map_err(Error::Account)?,
        );
        assert_eq!(budget.resident(), 8);
        assert!(!shared.as_ref().is_empty() && !other.as_ref().is_empty());
        let (left, right) = (
            shared.as_ref().as_ptr_range(),
            other.as_ref().as_ptr_range(),
        );
        assert!(left.end <= right.start || right.end <= left.start);
        assert!(root.is_full());
        drop(first);
        drop(second);
        assert!(!root.has_returned());
        drop(other);
        assert_eq!(root.pop_returned(), Some(1));
        assert!(!root.is_full());
        assert_eq!(budget.resident(), 4);
        drop(shared);
        assert_eq!(budget.resident(), 0);
        assert_eq!(root.pop_returned(), Some(0));
        assert_eq!(root.pop_returned(), None);
        Ok(())
    });
    // SAFETY: the generative call ended every native token, loan and account.
    unsafe { arena.refund_ended() };
    result
}

#[test]
fn projected_prefix() {
    use o3::base::cell::region;

    Item::try_scope(|mut unique, _, arena| {
        let pointer = unique.as_slice().as_ptr();
        let prefix = unique
            .try_take(NonZero::<usize>::MIN.saturating_add(2))
            .expect("three-byte prefix");
        let prefix = region::Seed::scope(&mut (), |seed, ()| {
            let owner = scope::Owner::new(prefix, seed);
            let (_, _, rest) = owner
                .view()
                .try_split_at(NonZero::<usize>::MIN)
                .expect("first prefix byte");
            owner.project(rest)
        });
        assert_eq!(prefix.as_ref(), b"xa");
        assert_eq!(prefix.as_ref().as_ptr(), pointer.wrapping_add(1));
        let empty = region::Seed::scope(&mut (), |seed, ()| {
            let owner = scope::Owner::new(prefix, seed);
            let (_, _, rest) = owner
                .view()
                .try_split_at(NonZero::<usize>::MIN.saturating_add(1))
                .expect("complete prefix");
            owner.project(rest)
        });
        assert!(empty.as_ref().is_empty());
        assert!(!arena.has_returned());
        assert_eq!(unique.as_slice(), b"ctly");
        drop(unique);
        assert!(arena.has_returned());
    })
    .expect("provided prefix projection");
}

#[test]
fn chunks_preserve_owner() {
    use buffer::raw::Freeze as _;

    Item::try_scope(|mut unique, budget, arena| {
        let start = unique.as_slice().as_ptr();
        let size = NonZero::<usize>::MIN.saturating_add(2);
        let held = {
            let (mut first, mut second) = {
                let mut chunks = unique.chunks_mut(size);
                (
                    chunks.next().expect("first chunk"),
                    chunks.next().expect("second chunk"),
                )
            };
            first.as_mut()[0] = b'E';
            second.as_mut()[0] = b'C';
            assert_eq!(second.as_ref(), b"Ctl");
            first.freeze().try_account(budget).expect("original slot")
        };
        assert!(unique.as_slice().is_empty());
        drop(unique);
        assert_eq!(held.as_ref(), b"Exa");
        assert_eq!(held.as_ref().as_ptr(), start);
        assert_eq!(budget.resident(), 7);
        assert!(!arena.has_returned());
    })
    .expect("provided charge fixture");
}

#[test]
fn releases_empty() {
    let mut arena = provided::raw::Arena::<[u8; 0]>::try_allocate(NonZero::<u32>::MIN)
        .expect("one slot")
        .initialize(());
    let mut domain = resident::Domain::new();
    arena.scope(Pin::new(&mut domain), |seed, arena, domain| {
        let budget = domain
            .get_mut()
            .try_budget(0, seed)
            .expect("empty budget");
        let empty = arena
            .vacant()
            .expect("vacant")
            .try_insert([], 0)
            .expect("empty item")
            .bill::<provided::raw::Paid<()>>()
            .into_shared()
            .try_account(budget)
            .expect("empty prefix");
        let empty = storage::Shared::<resident::State<'_>>::from(empty);
        assert_eq!(arena.pop_returned(), Some([]));
        assert!(empty.is_empty());
    });
}

#[test]
fn keeps_foreign_charge() {
    let mut arena = provided::raw::Arena::<_, _>::try_allocate(NonZero::<u32>::MIN)
        .expect("one-slot arena must allocate")
        .initialize(());
    let mut domains = (resident::Domain::new(), resident::Domain::new());
    arena.scope(Pin::new(&mut domains), |seed, arena, domains| {
        let (first, second) = domains.get_mut();
        let (left, right) = seed.split();
        let first = first
            .try_budget(1, left)
            .expect("first empty domain must accept its budget");
        let second = second
            .try_budget(1, right)
            .expect("second empty domain must accept its budget");
        {
            let owner = {
                let slot = arena.vacant().expect("initial vacancy must exist");
                let source = slot.try_insert([7], 1);
                let source = source.expect("buffer transition accepted");

                let source = source.bill::<provided::raw::Paid<()>>().into_shared();
                let view = {
                    let result = Tracker::assert_idle(|| source.try_account(first));
                    let owner = result.expect("first budget must admit its owner");
                    assert_eq!(owner.as_ref(), &[7]);
                    let view = buffer::View::new(&source);
                    for (limit, accepted) in [(1, true), (0, false)] {
                        let mut alias = MaybeUninit::<storage::Shared<hold::Owner<'_>>>::uninit();
                        let alias = match Retain::try_share(
                            view,
                            first,
                            Bound::new(limit),
                            slot::Vacant::new(&mut alias),
                        )
                        .expect("existing edge")
                        {
                            ControlFlow::Continue(alias) => Some(alias.into_inner()),
                            ControlFlow::Break(_) => None,
                        };
                        assert_eq!(
                            alias.as_ref().map(|view| view.as_ref().as_ptr()),
                            accepted.then_some(owner.as_ref().as_ptr())
                        );
                        assert_eq!((first.resident(), second.resident()), (1, 0));
                    }
                    assert_eq!(view.as_slice(), &[7]);
                    assert_eq!((first.resident(), second.resident()), (1, 0));
                    view
                };
                assert_eq!(first.resident(), 0);
                let mut owner = MaybeUninit::<storage::Shared<hold::Owner<'_>>>::uninit();
                let retry = Tracker::assert_idle(|| {
                    Retain::try_retain(view, first, slot::Vacant::new(&mut owner))
                });
                let owner = retry
                    .expect("the retry must retain within the matching resident domain")
                    .into_inner();
                assert_eq!(owner.as_ref().as_ptr(), source.as_ref().as_ptr());
                assert_eq!((first.resident(), second.resident()), (1, 0));
                owner
            };
            assert!(!arena.has_returned());
            assert_eq!(owner.as_ref(), &[7]);
        }
        assert_eq!((first.resident(), second.resident()), (0, 0));
        assert!(matches!(arena.pop_returned(), Some([7])));
        assert!(!arena.has_returned());
    });
}

#[test]
fn reuses_capped() {
    use buffer::bytes::bounded;

    Item::try_scope(|unique, budget, arena| {
        let source = bounded::Value::try_new(unique.into_shared())
            .map_err(|rejected| rejected.into_parts().1)
            .expect("bounded registration");
        let bound = buffer::View::new(&source);
        let limit = 7;
        let mut first = MaybeUninit::<storage::Shared<hold::Owner<'_>>>::uninit();
        assert!(
            Retain::try_share(bound, budget, Bound::new(limit - 1), slot::Vacant::new(&mut first))
                .expect("cap")
                .is_break()
        );
        assert_eq!(budget.resident(), 0);
        {
            let _charge = budget.any().try_charge(1).expect("competing charge");
            assert!(matches!(
                Retain::try_share(bound, budget, Bound::new(limit + 1), slot::Vacant::new(&mut first))
                    .map_err(|rejected| rejected.into_parts().1),
                Err(hold::Error::Account(account::Cause::Budget(error)))
                    if error.into_parts() == (NonZero::<usize>::MIN.saturating_add(6), 6)
            ));
        }
        let first = match Retain::try_share(bound, budget, Bound::new(limit), slot::Vacant::new(&mut first))
            .expect("fresh")
        {
            ControlFlow::Continue(first) => first.into_inner(),
            ControlFlow::Break(_) => panic!("admitted"),
        };
        assert_eq!(first.as_ref().as_ptr(), source.as_ref().as_ptr());
        let mut last = MaybeUninit::<storage::Shared<hold::Owner<'_>>>::uninit();
        assert!(
            Retain::try_share(bound, budget, Bound::new(limit - 1), slot::Vacant::new(&mut last))
                .expect("used cap")
                .is_break()
        );
        let last = match Retain::try_share(bound, budget, Bound::new(limit), slot::Vacant::new(&mut last))
            .expect("reuse")
        {
            ControlFlow::Continue(last) => last.into_inner(),
            ControlFlow::Break(_) => panic!("accounted"),
        };
        drop(first);
        assert_eq!(budget.resident(), 7);
        assert_eq!(last.as_ref().as_ptr(), source.as_ref().as_ptr());
        drop(last);
        assert_eq!(budget.resident(), 0);
        assert!(!arena.has_returned());
    })
    .expect("provided charge fixture");
}

#[test]
fn caps_shared() {
    Capacity(1).scope(|budget| {
        let budget = budget.any();
        let source = storage::Shared::try_copy(b"payload").expect("source backing");
        let _charge = budget.try_charge(1).expect("other backing");
        let bound = buffer::View::new(&source);
        let mut held = MaybeUninit::<storage::Shared<hold::Owner<'_>>>::uninit();
        assert!(
            Retain::try_share(bound, budget, Bound::new(7), slot::Vacant::new(&mut held))
                .expect("full ceiling")
                .is_break()
        );
        let held = match Retain::try_share(bound, budget, Bound::new(8), slot::Vacant::new(&mut held))
            .expect("legacy")
        {
            ControlFlow::Continue(held) => held.into_inner(),
            ControlFlow::Break(_) => panic!("full ceiling fits"),
        };
        assert_eq!(held.as_ref().as_ptr(), source.as_ref().as_ptr());
        assert_eq!(budget.resident(), 1);
        let logical = NonZero::new(bound.len()).expect("the bound view is not empty");
        assert!(!hold::Policy::new(usize::MAX, 0).can_share(logical, &bound));
        let empty = bound.try_get(0..0).expect("empty range");
        assert!(
            !NonZero::new(empty.len())
                .is_some_and(|logical| hold::Policy::new(0, usize::MAX).can_share(logical, &empty))
        );
        let mut output = MaybeUninit::<storage::Shared<hold::Owner<'_>>>::uninit();
        let empty = Tracker::assert_idle(|| {
            Retain::try_share(empty, budget, Bound::new(8), slot::Vacant::new(&mut output))
        });
        let empty = match empty.expect("empty cap") {
            ControlFlow::Continue(empty) => empty.into_inner(),
            ControlFlow::Break(_) => panic!("raw empty retention"),
        };
        assert!(empty.as_ref().is_empty());
        assert_eq!(budget.resident(), 1);
    });
}

#[test]
fn shares_proved_charge() {
    Item::try_scope(|unique, budget, arena| {
        let held = {
            let source = unique.into_shared();
            {
                let _full = budget.any().try_charge(7).expect("full budget");
                assert!(
                    matches!(source.try_get(6..8, budget), Err(account::Error::Range(e))
                    if (e.start(), e.end(), e.len()) == (6, 8, 7))
                );
            }
            {
                let prefix = {
                    let held = source
                        .try_account(budget)
                        .expect("shared owner must fit its budget");
                    {
                        let again = source
                            .try_get(1..4, budget)
                            .expect("shared owner must reuse its charge");
                        assert_eq!(again.as_ref(), b"xac");
                    }
                    assert_eq!(budget.resident(), 7);
                    let clone = held.try_clone().expect("retained edge must be clonable");
                    let view = buffer::View::new(&clone)
                        .try_get(0..3)
                        .expect("proved owner's prefix must be in range");
                    view.try_retain()
                        .expect("proved prefix must retain its owner")
                };
                assert_eq!(budget.resident(), 7);
                assert_eq!(prefix.as_ref(), b"exa");
                assert!(!arena.has_returned());
            }
            assert_eq!(budget.resident(), 0);
            assert!(!arena.has_returned());
            let held = source
                .try_account(budget)
                .expect("released owner must fit its budget");
            let held = storage::Shared::<resident::State<'_>>::from(held);
            let clone = held.try_clone().expect("registered owner must retain");
            assert_eq!(held.as_ref().as_ptr_range(), clone.as_ref().as_ptr_range());
            held
        };
        assert!(!arena.has_returned());
        assert_eq!(budget.resident(), 7);
        assert_eq!(held.as_ref(), b"exactly");
        assert_eq!(buffer::Residency::resident(&held), 7);
    })
    .expect("provided charge fixture");
}

#[test]
fn copies_bounded_retention() {
    use buffer::{Residency as _, bytes::bounded};

    let mut arena = provided::raw::Arena::<_, _>::try_allocate(NonZero::<u32>::MIN)
        .expect("one-slot arena")
        .initialize(());
    let mut domain = resident::Domain::new();
    arena.scope(Pin::new(&mut domain), |seed, arena, domain| {
        let budget = domain
            .get_mut()
            .try_budget(7, seed)
            .expect("copy budget");
        let unique = arena
            .vacant()
            .expect("initial vacancy")
            .try_insert(*b"exactly", 7)
            .expect("provided bytes")
            .bill::<provided::raw::Paid<()>>();
        let source = bounded::Value::try_new(unique.into_shared())
            .map_err(|rejected| rejected.into_parts().1)
            .expect("bounded registration");
        let bound = buffer::View::new(&source);
        let logical = NonZero::new(bound.len()).expect("the bound view is not empty");
        assert!(!hint::black_box(hold::Policy::new(usize::MAX, 0)).can_share(logical, &bound));
        let mut held = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
        let held = Retain::try_copy(bound, budget, slot::Vacant::new(&mut held))
            .expect("bounded copy")
            .into_inner();
        assert_eq!(held.as_ref(), source.as_ref());
        assert_ne!(held.as_ref().as_ptr(), source.as_ref().as_ptr());
        assert_eq!(held.resident(), 7);
    });
}

#[test]
fn keeps_registration() {
    use buffer::{Residency as _, bytes::bounded, write::consume::Consume as _};
    Item::try_scope(|unique, budget, arena| {
        let mut selected = {
            let source = bounded::Value::try_new(unique.into_shared());
            let source = source
                .map_err(|rejected| rejected.into_parts().1)
                .expect("buffer extent fits the signed count");
            let pointer = source.as_ref().as_ptr();
            let head = buffer::View::new(&source)
                .get(0..2)
                .expect("two-byte header")
                .as_slice();
            assert_eq!(head, b"ex");
            assert_eq!(head.as_ptr(), pointer);
            let mut held = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
            let held =
                Retain::try_retain(buffer::View::new(&source), budget, slot::Vacant::new(&mut held))
                    .expect("registered retention")
                    .into_inner();
            assert_eq!(held.as_ref().as_ptr(), pointer);
            assert_eq!(held.resident(), 7);
            let clone = held.try_clone().expect("registered edge");
            let selected = clone.project(1..4);
            let selected = selected.expect("buffer transition accepted");
            assert_eq!(selected.as_ref(), b"xac");
            assert_eq!(selected.as_ref().as_ptr(), pointer.wrapping_add(1));
            selected
        };
        assert_eq!(budget.resident(), 7);
        assert!(!arena.has_returned());
        selected.try_consume(3).expect("complete selected range");
        assert_eq!(budget.resident(), 0);
        assert!(arena.has_returned());
    })
    .expect("provided charge fixture");
}

#[test]
fn reuses_last_registration() {
    use common::buffer::provided::scope::Item;
    use o3::base::cell::region;

    let drops = Cell::new(Some(0));
    let mut domain = resident::Domain::new();
    let mut arena =
        provided::raw::Arena::<_, _, ()>::try_allocate(NonZero::<u32>::MIN.saturating_add(1))
            .expect("two independent slots")
            .initialize(Context);
    let mut state = (&mut arena, &mut domain);
    region::Seed::scope(&mut state, |seed, (arena, domain)| {
        let budget = domain.try_budget(8, seed).expect("fresh budget");
        // SAFETY: this generation retains both the arena and its paying domain.
        let root = unsafe { arena.enter(1) };
        let first = root.try_vacant().expect("first resident slot");
        let second = root.try_vacant().expect("second resident slot");
        // SAFETY: Context projects each item's complete initialized four-byte extent.
        let first =
            unsafe { buffer::raw::Fixed::insert(first, Item(*b"held", common::Counted(&drops))) }
                .bill::<provided::raw::Paid<()>>()
                .into_shared();
        let second =
            unsafe { buffer::raw::Fixed::insert(second, Item(*b"live", common::Counted(&drops))) }
                .bill::<provided::raw::Paid<()>>()
                .into_shared();
        let held = first.try_account(budget).expect("first registration");
        let alias = held
            .try_clone()
            .expect("second edge of the same registration");
        let full = Some(account::Cause::Exhausted { count: 1, limit: 1 });
        assert_eq!(second.try_account(budget).err(), full);
        drop(held);
        assert_eq!(budget.resident(), 4);
        assert_eq!(second.try_account(budget).err(), full);
        drop(alias);
        assert_eq!(budget.resident(), 0);
        assert!(
            !root.has_returned(),
            "unaccounted live owners retain their slots"
        );
        let held = second
            .try_account(budget)
            .expect("released registration reused");
        assert_eq!(budget.resident(), 4);
        drop(held);
        assert_eq!(budget.resident(), 0);
    });
    assert_eq!(drops.get(), Some(0));
    // SAFETY: all generation loans ended; this exact paying domain remains live.
    unsafe { arena.refund_ended() };
    assert_eq!(drops.get(), Some(2));
}

#[test]
fn rejects_without_refund() {
    use buffer::bytes::bounded;

    Item::try_scope(|unique, budget, arena| {
        let (held, pointer) = {
            let source = bounded::Value::try_new(unique.into_shared())
                .map_err(|rejected| rejected.into_parts().1)
                .expect("bounded registration");
            let mut held = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
            let held =
                Retain::try_retain(buffer::View::new(&source), budget, slot::Vacant::new(&mut held))
                    .expect("registered retention")
                    .into_inner();
            let pointer = held.as_ref().as_ptr();
            (held, pointer)
        };
        let Err(rejected) = held.project(7..8) else {
            panic!("range exceeds registration");
        };
        let (held, error) = rejected.into_parts();
        assert_eq!((error.start(), error.end(), error.len()), (7, 8, 7));
        assert_eq!(held.as_ref(), b"exactly");
        assert_eq!(held.as_ref().as_ptr(), pointer);
        assert_eq!(budget.resident(), 7);
        assert!(!arena.has_returned());
        let empty = held.project(7..7).expect("empty endpoint");
        assert!(empty.as_ref().is_empty());
        assert_eq!(budget.resident(), 0);
        assert!(arena.has_returned());
    })
    .expect("provided charge fixture");
}

#[test]
fn bounds_nested_prefix() {
    use buffer::{
        bytes::bounded::{self, raw::Input},
        raw::Freeze as _,
    };

    Item::try_scope(|unique, budget, arena| {
        let held = {
            let proof = unsafe { Input::new(unique) };
            let mut source = bounded::Value::from_raw(proof);
            let pointer = source.as_ref().as_ptr();
            let eight = NonZero::<usize>::MIN.saturating_add(7);
            Capacity(7).rejects(provided::Mutable::try_take(&mut source, eight), 8);
            assert_eq!(source.as_ref(), b"exactly");
            assert_eq!(source.as_ref().as_ptr(), pointer);
            assert_eq!(budget.resident(), 0);
            assert!(!arena.has_returned());

            let four = NonZero::<usize>::MIN.saturating_add(3);
            let mut prefix =
                provided::Mutable::try_take(&mut source, four).expect("four-byte prefix");
            let mut head = prefix
                .try_take(NonZero::<usize>::MIN.saturating_add(2))
                .expect("three-byte nested prefix");
            let two = NonZero::<usize>::MIN.saturating_add(1);
            Capacity(1).rejects(prefix.try_take(two), 2);
            assert_eq!(prefix.as_ref(), b"c");
            head.as_mut()[0] = b'E';
            let head = head.freeze();
            assert_eq!(head.as_ref().as_ptr(), pointer);
            {
                let _charge = budget.any().try_charge(1).expect("one-byte charge");
                assert!(
                    matches!(head.try_account(budget), Err(account::Cause::Budget(error))
                    if error.into_parts() == (NonZero::<usize>::MIN.saturating_add(6), 6))
                );
                assert_eq!(budget.resident(), 1);
                assert_eq!(head.as_ref(), b"Exa");
            }
            let held = head.try_account(budget).expect("original registration");
            prefix.as_mut()[0] = b'C';
            assert_eq!(prefix.as_ref(), b"C");
            source.as_mut()[0] = b'T';
            let source = source.freeze();
            assert_eq!(source.as_ref(), b"Tly");
            assert_eq!(source.as_ref().as_ptr(), pointer.wrapping_add(4));
            assert_eq!(held.as_ref(), b"Exa");
            assert_eq!(held.as_ref().as_ptr(), pointer);
            held
        };
        assert_eq!(budget.resident(), 7);
        assert!(!arena.has_returned());
        assert_eq!(held.as_ref(), b"Exa");
    })
    .expect("provided charge fixture");
}

#[test]
fn binds_vector() {
    let mut bytes = b"payload".to_vec();
    let sibling = {
        let result = storage::Shared::try_from(&mut bytes);
        let source = result.expect("vector control block allocates");
        let result = Tracker::assert_idle(|| source.try_clone());
        let sibling = result.expect("vector edge retains");
        let sibling = storage::Shared::<resident::State<'_>>::from(sibling);
        assert_eq!(
            source.as_ref().as_ptr_range(),
            sibling.as_ref().as_ptr_range()
        );
        assert_eq!(
            buffer::Residency::resident(&source),
            buffer::Residency::resident(&sibling)
        );
        sibling
    };
    let result = Tracker::assert_idle(|| sibling.try_detach());
    let sibling = result.expect("sole buffer owner must detach");
    assert_eq!(sibling.as_ref(), b"payload");
}

#[test]
fn clones_allocation() {
    Capacity(14).scope(|budget| {
        let budget = budget.any();
        {
            let sibling = {
                let result = resident::Exact::try_copy(budget, b"payload");
                let source = result.expect("first allocation fits budget");
                let source = source.into_shared();
                let result = Tracker::assert_idle(|| source.try_clone());
                let sibling = result.expect("allocation edge retains");
                let result = resident::Exact::try_copy(budget, b"payload");
                let foreign = result.expect("second allocation fits budget");
                let foreign = foreign.into_shared();
                let (left, other) = (
                    source.as_ref().as_ptr_range(),
                    foreign.as_ref().as_ptr_range(),
                );
                assert_eq!(left, sibling.as_ref().as_ptr_range());
                assert!(left.end <= other.start || other.end <= left.start);
                assert_eq!(buffer::Residency::resident(&source), 7);
                sibling
            };
            assert_eq!(budget.resident(), 7);
            assert_eq!(sibling.as_ref(), b"payload");
        }
        assert_eq!(budget.resident(), 0);
    });
}
