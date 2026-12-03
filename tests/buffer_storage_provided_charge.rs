pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, hint, mem::MaybeUninit, num::NonZero, pin::Pin};

use common::{
    alloc::system::Tracker,
    buffer::{
        domain::Capacity,
        provided::Error,
        provided::{Item, scope::Context},
    },
};
use o3::buffer::{
    self,
    bytes::scope,
    hold::{self, raw::Retain},
    resident,
    storage::{
        self, backing,
        provided::{self, Frozen as _, Mutable as _, account, native},
    },
};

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
    let result = region::Token::scope_pinned(Pin::new(&mut state), |token, state| {
        let (arena, domain) = state.get_mut();
        let budget = domain.try_budget(8, token.proof()).map_err(Error::Budget)?;
        // SAFETY: this test owns both cells and all native tokens in this generation.
        let root = unsafe { arena.enter(2) };
        assert!(matches!(unsafe { root.select(2) }, Err(error) if error.index == 2));
        let mut first = MaybeUninit::uninit();
        let mut second = MaybeUninit::uninit();
        // SAFETY: the same native owner transfers each distinct BID exactly once.
        let pending = unsafe { root.select(0) }.map_err(Error::NativeIndex)?;
        let pending = match unsafe { pending.publish(0, 5, slot::raw::Vacant::new(&mut first)) } {
            Err((pending, error)) => {
                assert_eq!((error.projected(), error.resident()), (5, 4));
                pending
            }
            Ok(_) => return Err(Error::SlotEmpty),
        };
        assert!(!root.is_full());
        assert!(!root.has_returned());
        // SAFETY: retry retains the same original packet BID and initialized prefix.
        let first = unsafe { pending.publish(0, 3, slot::raw::Vacant::new(&mut first)) }
            .map_err(|(_, error)| Error::Projection(error))?;
        let first = first.into_inner().into_shared();
        let held = first.try_account(&budget).map_err(Error::Account)?;
        let shared = storage::Shared::<resident::State<'_>>::from(held);
        assert_eq!(shared.as_ref(), b"abc");
        assert_eq!(budget.resident(), 4);
        // SAFETY: the second completion transfers the other original cell.
        let pending = unsafe { root.select(1) }.map_err(Error::NativeIndex)?;
        let second = unsafe { pending.publish(1, 4, slot::raw::Vacant::new(&mut second)) }
            .map_err(|(_, error)| Error::Projection(error))?;
        let second = second.into_inner().into_shared();
        let other = storage::Shared::<resident::State<'_>>::from(
            second.try_account(&budget).map_err(Error::Account)?,
        );
        assert_eq!(budget.resident(), 8);
        if let (Some(first), Some(second)) = (
            backing::View::from_scoped(&shared),
            backing::View::from_scoped(&other),
        ) {
            assert!(!first.contains(&second));
            assert!(!second.contains(&first));
        } else {
            return Err(Error::SlotEmpty);
        }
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
        // SAFETY: this cell was returned and is exclusively issued again.
        let pending = unsafe { root.select(1) }.map_err(Error::NativeIndex)?;
        assert_eq!(pending.into_index(), 1);
        Ok(())
    });
    // SAFETY: the generative call ended every native token, loan and account.
    unsafe { arena.refund_ended() };
    result
}

#[test]
fn prefixes_preserve_owner() {
    use buffer::raw::Freeze as _;

    Item::try_scope(|unique, budget, arena| {
        let held = {
            let mut unique = unique;
            let three = NonZero::<usize>::MIN.saturating_add(2);
            let eight = NonZero::<usize>::MIN.saturating_add(7);
            assert!(
                matches!(unique.try_take(eight), Err(error) if error.into_parts() == (eight, 7))
            );
            assert_eq!(unique.as_slice(), b"exactly");
            assert_eq!(budget.resident(), 0);
            assert!(!arena.has_returned());

            let mut prefix = unique.try_take(three).expect("three-byte prefix must fit");
            prefix.as_mut()[0] = b'E';
            let pointer = prefix.as_ref().as_ptr();
            let prefix = prefix.freeze();
            assert_eq!(prefix.as_ref().as_ptr(), pointer);
            {
                let charge = budget.try_charge(1).expect("one-byte charge must fit");
                assert!(
                    matches!(prefix.try_account(&budget), Err(account::Cause::Budget(error))
            if error.into_parts() == (NonZero::<usize>::MIN.saturating_add(6), 6))
                );
                assert_eq!(budget.resident(), charge.capacity());
                assert_eq!(prefix.as_ref(), b"Exa");
            }
            let held = prefix
                .try_account(&budget)
                .expect("prefix must retain its owner");
            assert_eq!(unique.as_slice(), b"ctly");
            unique.as_mut_slice()[0] = b'C';
            assert_eq!(held.as_ref(), b"Exa");
            assert_eq!(unique.as_slice(), b"Ctly");
            assert_eq!(budget.resident(), 7);
            held
        };
        assert!(!arena.has_returned());
        assert_eq!(held.as_ref(), b"Exa");
    })
    .expect("provided charge fixture");
}

#[test]
fn projected_prefix() {
    Item::try_scope(|mut unique, _, arena| {
        let pointer = unique.as_slice().as_ptr();
        let prefix = unique
            .try_take(NonZero::<usize>::MIN.saturating_add(2))
            .expect("three-byte prefix");
        let prefix = scope::Owner::with(prefix, |owner| {
            let (_, _, rest) = owner
                .view()
                .try_split_at(NonZero::<usize>::MIN)
                .expect("first prefix byte");
            owner.project(rest)
        });
        assert_eq!(prefix.as_ref(), b"xa");
        assert_eq!(prefix.as_ref().as_ptr(), pointer.wrapping_add(1));
        let empty = scope::Owner::with(prefix, |owner| {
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
            first.freeze().try_account(&budget).expect("original slot")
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
    arena.scope(Pin::new(&mut domain), |token, arena, domain| {
        let budget = domain
            .get_mut()
            .try_budget(0, token.proof())
            .expect("empty budget");
        let empty = arena
            .vacant()
            .expect("vacant")
            .try_insert([], 0)
            .expect("empty item")
            .try_account(&budget)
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
    arena.scope(Pin::new(&mut domains), |token, arena, domains| {
        let (first, second) = domains.get_mut();
        let first = first
            .try_budget(1, token.proof())
            .expect("first empty domain must accept its budget");
        let second = second
            .try_budget(1, token.proof())
            .expect("second empty domain must accept its budget");
        {
            let owner = {
                let slot = arena.vacant().expect("initial vacancy must exist");
                let source = slot.try_insert([7], 1);
                let source = source.expect("buffer transition accepted");

                let source = source.into_shared();
                let view = {
                    let (result, ops) = Tracker::measure(|| {
                        (source.try_account(&first), source.try_account(&second))
                    });
                    assert_eq!(ops, [0; 4]);
                    let owner = result.0.expect("first budget must admit its owner");
                    assert_eq!(owner.as_ref(), &[7]);
                    assert!(matches!(result.1, Err(account::Cause::Foreign)));
                    for (budget, limit, accepted) in [
                        (&first, 1, true),
                        (&first, 0, false),
                        (&second, 0, false),
                        (&second, 1, true),
                    ] {
                        let selected = buffer::View::new(&owner);
                        let mut alias = MaybeUninit::<storage::Shared<hold::Owner<'_>>>::uninit();
                        let alias = if Retain::try_share(selected, budget, limit, &mut alias)
                            .expect("existing edge")
                        {
                            Some(unsafe { alias.assume_init() })
                        } else {
                            None
                        };
                        assert_eq!(
                            alias.as_ref().map(|view| view.as_ref().as_ptr()),
                            accepted.then_some(owner.as_ref().as_ptr())
                        );
                        assert_eq!((first.resident(), second.resident()), (1, 0));
                    }
                    let view = buffer::View::new(&source);
                    let mut retained = MaybeUninit::<storage::Shared<hold::Owner<'_>>>::uninit();
                    {
                        let _charge = second.try_charge(1).expect("foreign budget charge");
                        std::assert_matches!(
                            Retain::try_share(view, &second, 0, &mut retained),
                            Err(hold::Error::Account(account::Cause::Foreign))
                        );
                    }
                    let (result, ops) =
                        Tracker::measure(|| Retain::try_retain(view, &second, &mut retained));
                    assert_eq!(ops, [0; 4]);
                    std::assert_matches!(
                        result,
                        Err(hold::Error::Account(account::Cause::Foreign))
                    );
                    assert_eq!(view.as_slice(), &[7]);
                    assert_eq!((first.resident(), second.resident()), (1, 0));
                    view
                };
                assert_eq!(first.resident(), 0);
                let mut owner = MaybeUninit::<storage::Shared<hold::Owner<'_>>>::uninit();
                let (retry, ops) =
                    Tracker::measure(|| Retain::try_retain(view, &second, &mut owner));
                assert_eq!(ops, [0; 4]);
                retry.expect("the retry must retain within the matching resident domain");
                let owner = unsafe { owner.assume_init() };
                assert_eq!(owner.as_ref().as_ptr(), source.as_ref().as_ptr());
                assert_eq!((first.resident(), second.resident()), (0, 1));
                owner
            };
            assert!(!arena.has_returned());
            assert_eq!(owner.as_ref(), &[7]);
        }
        assert_eq!(second.resident(), 0);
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
        assert!(!Retain::try_share(bound, &budget, limit - 1, &mut first).expect("cap"));
        assert_eq!(budget.resident(), 0);
        {
            let _charge = budget.try_charge(1).expect("competing charge");
            assert!(matches!(
                Retain::try_share(bound, &budget, limit + 1, &mut first),
                Err(hold::Error::Account(account::Cause::Budget(error)))
                    if error.into_parts() == (NonZero::<usize>::MIN.saturating_add(6), 6)
            ));
        }
        assert!(
            Retain::try_share(bound, &budget, limit, &mut first).expect("fresh"),
            "admitted"
        );
        let first = unsafe { first.assume_init() };
        assert_eq!(first.as_ref().as_ptr(), source.as_ref().as_ptr());
        let mut last = MaybeUninit::<storage::Shared<hold::Owner<'_>>>::uninit();
        assert!(!Retain::try_share(bound, &budget, limit - 1, &mut last).expect("used cap"));
        assert!(
            Retain::try_share(bound, &budget, limit, &mut last).expect("reuse"),
            "accounted"
        );
        let last = unsafe { last.assume_init() };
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
    Capacity(1)
        .try_scope(|budget| {
            let source = storage::Shared::try_copy(b"payload").expect("source backing");
            let _charge = budget.try_charge(1).expect("other backing");
            let bound = buffer::View::new(&source);
            let mut held = MaybeUninit::<storage::Shared<hold::Owner<'_>>>::uninit();
            assert!(!Retain::try_share(bound, &budget, 7, &mut held).expect("full ceiling"));
            assert!(
                Retain::try_share(bound, &budget, 8, &mut held).expect("legacy"),
                "full ceiling fits"
            );
            let held = unsafe { held.assume_init() };
            assert_eq!(held.as_ref().as_ptr(), source.as_ref().as_ptr());
            assert_eq!(budget.resident(), 1);
            assert!(!hold::Policy::compact().can_share(bound.len(), &bound));
            let empty = bound.try_get(0..0).expect("empty range");
            assert!(!hold::Policy::share().can_share(empty.len(), &empty));
            let mut output = MaybeUninit::<storage::Shared<hold::Owner<'_>>>::uninit();
            let (empty, activity) =
                Tracker::measure(|| Retain::try_share(empty, &budget, 8, &mut output));
            assert_eq!(activity, [0; 4]);
            assert!(empty.expect("empty cap"), "raw empty retention");
            let empty = unsafe { output.assume_init() };
            assert!(empty.as_ref().is_empty());
            assert_eq!(budget.resident(), 1);
        })
        .expect("resident domain");
}

#[test]
fn shares_proved_charge() {
    Item::try_scope(|unique, budget, arena| {
        let held = {
            let source = unique.into_shared();
            {
                let _full = budget.try_charge(7).expect("full budget");
                assert!(
                    matches!(source.try_get(6..8, &budget), Err(account::Error::Range(e))
                    if (e.start(), e.end(), e.len()) == (6, 8, 7))
                );
            }
            {
                let prefix = {
                    let held = source
                        .try_account(&budget)
                        .expect("shared owner must fit its budget");
                    {
                        let again = source
                            .try_get(1..4, &budget)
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
                .try_account(&budget)
                .expect("released owner must fit its budget");
            let held = storage::Shared::<resident::State<'_>>::from(held);
            let backing = backing::View::from_scoped(&held).expect("registered owner has backing");
            let clone = held.try_clone().expect("registered owner must retain");
            let sibling = backing::View::from_scoped(&clone).expect("registered clone has backing");
            assert!(backing.contains(&sibling) && sibling.contains(&backing));
            held
        };
        assert!(!arena.has_returned());
        assert_eq!(budget.resident(), 7);
        assert_eq!(held.as_ref(), b"exactly");
        let _backing = backing::View::from_scoped(&held).expect("retained owner has backing");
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
    arena.scope(Pin::new(&mut domain), |token, arena, domain| {
        let budget = domain
            .get_mut()
            .try_budget(7, token.proof())
            .expect("copy budget");
        let unique = arena
            .vacant()
            .expect("initial vacancy")
            .try_insert(*b"exactly", 7)
            .expect("provided bytes");
        let source = bounded::Value::try_new(unique.into_shared())
            .map_err(|rejected| rejected.into_parts().1)
            .expect("bounded registration");
        let bound = buffer::View::new(&source);
        assert!(!hint::black_box(hold::Policy::compact()).can_share(bound.len(), &bound));
        let mut held = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
        Retain::try_copy(bound, &budget, &mut held).expect("bounded copy");
        let held = unsafe { held.assume_init() };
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
            let (head, _) = buffer::View::new(&source)
                .try_split::<2>()
                .expect("two-byte header");
            assert_eq!(head, b"ex");
            assert_eq!(head.as_ptr(), pointer);
            let mut held = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
            Retain::try_retain(buffer::View::new(&source), &budget, &mut held)
                .expect("registered retention");
            let held = unsafe { held.assume_init() };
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
    let (rejected, resident, returned) =
        region::Token::scope_pinned(Pin::new(&mut state), |token, state| {
            let (arena, domain) = state.get_mut();
            let budget = domain.try_budget(8, token.proof()).expect("fresh budget");
            // SAFETY: this generation retains both the arena and its paying domain.
            let root = unsafe { arena.enter(1) };
            let first = root.try_vacant().expect("first resident slot");
            let second = root.try_vacant().expect("second resident slot");
            // SAFETY: Context projects each item's complete initialized four-byte extent.
            let first = unsafe {
                buffer::raw::Fixed::insert(first, Item(*b"held", common::Counted(&drops)))
            }
            .into_shared();
            let second = unsafe {
                buffer::raw::Fixed::insert(second, Item(*b"live", common::Counted(&drops)))
            }
            .into_shared();
            let held = first.try_account(&budget).expect("first registration");
            let alias = held
                .try_clone()
                .expect("second edge of the same registration");
            let initial = second
                .try_account(&budget)
                .err()
                .expect("one registration limit");
            drop(held);
            let retained = budget.resident();
            let cloned = second
                .try_account(&budget)
                .err()
                .expect("alias retains registration");
            drop(alias);
            let released = budget.resident();
            let returned = root.has_returned();
            let held = second
                .try_account(&budget)
                .expect("released registration reused");
            let admitted = budget.resident();
            drop(held);
            (
                [initial, cloned],
                [retained, released, admitted, budget.resident()],
                returned,
            )
        });
    assert_eq!(
        rejected,
        [provided::account::Cause::Exhausted { count: 1, limit: 1 }; 2]
    );
    assert_eq!(resident, [4, 0, 4, 0]);
    assert!(!returned, "unaccounted live owners retain their slots");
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
            Retain::try_retain(buffer::View::new(&source), &budget, &mut held)
                .expect("registered retention");
            let held = unsafe { held.assume_init() };
            let pointer = held.as_ref().as_ptr();
            (held, pointer)
        };
        let result = held.project(7..8);
        let rejected = result.err().expect("range exceeds registration");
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
            let four = NonZero::<usize>::MIN.saturating_add(3);
            let mut prefix = provided::Mutable::try_take(&mut source, four)
                .expect("four-byte prefix");
            let head = prefix
                .try_take(NonZero::<usize>::MIN.saturating_add(2))
                .expect("three-byte nested prefix");
            let two = NonZero::<usize>::MIN.saturating_add(1);
            let error = prefix.try_take(two).err().expect("one byte remains");
            assert_eq!(error.into_parts(), (two, 1));
            assert_eq!(prefix.as_ref(), b"c");
            let head = head.freeze();
            let held = head.try_account(&budget).expect("original registration");
            source.as_mut()[0] = b'T';
            let source = source.freeze();
            assert_eq!(source.as_ref(), b"Tly");
            assert_eq!(source.as_ref().as_ptr(), pointer.wrapping_add(4));
            assert_eq!(held.as_ref(), b"exa");
            assert_eq!(held.as_ref().as_ptr(), pointer);
            held
        };
        assert_eq!(budget.resident(), 7);
        assert!(!arena.has_returned());
        assert_eq!(held.as_ref(), b"exa");
    })
    .expect("provided charge fixture");
}

#[test]
fn binds_vector() {
    let mut bytes = b"payload".to_vec();
    let sibling = {
        let result = storage::Shared::try_from(&mut bytes);
        let source = result.expect("vector control block allocates");
        let (result, activity) = Tracker::measure(|| source.try_clone());
        assert_eq!(activity, [0; 4]);
        let sibling = result.expect("vector edge retains");
        let sibling = storage::Shared::<resident::State<'_>>::from(sibling);
        let views = backing::View::from_plain(&source).zip(backing::View::from_scoped(&sibling));
        let (left, right) = views.expect("both vector owners have backing");
        assert!(left.contains(&right) && right.contains(&left));
        assert_eq!(
            buffer::Residency::resident(&source),
            buffer::Residency::resident(&sibling)
        );
        sibling
    };
    let (result, activity) = Tracker::measure(|| sibling.try_detach());
    assert_eq!(activity, [0; 4]);
    let sibling = result.expect("sole buffer owner must detach");
    assert_eq!(sibling.as_ref(), b"payload");
}

#[test]
fn clones_allocation() {
    Capacity(14)
        .try_scope(|budget| {
            {
                let sibling = {
                    let result = resident::Exact::try_copy(&budget, b"payload");
                    let source = result.expect("first allocation fits budget");
                    let source = source.into_shared();
                    let (result, activity) = Tracker::measure(|| source.try_clone());
                    assert_eq!(activity, [0; 4]);
                    let sibling = result.expect("allocation edge retains");
                    let result = resident::Exact::try_copy(&budget, b"payload");
                    let foreign = result.expect("second allocation fits budget");
                    let foreign = foreign.into_shared();
                    let views = backing::View::from_scoped(&source)
                        .zip(backing::View::from_scoped(&sibling))
                        .zip(backing::View::from_scoped(&foreign));
                    let ((left, right), other) = views.expect("all allocation owners have backing");
                    assert!(left.contains(&right) && right.contains(&left));
                    assert!(!left.contains(&other) && !other.contains(&left));
                    assert_eq!(buffer::Residency::resident(&source), 7);
                    sibling
                };
                assert_eq!(budget.resident(), 7);
                assert_eq!(sibling.as_ref(), b"payload");
            }
            assert_eq!(budget.resident(), 0);
        })
        .expect("resident test domain must admit its budget");
}
