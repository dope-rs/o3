pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, mem, num, pin};

use common::{
    Counted,
    alloc::system::Tracker,
    buffer::{
        domain::Capacity,
        provided::scope::{Context, Item},
    },
};
use o3::{
    alloc,
    base::cell::region,
    buffer::{
        self, Residency as _,
        bytes::bounded,
        resident,
        storage::{self, Owned, backing, provided, provided::account},
        write::{self, Commit, Sink as _, SpareExt as _},
    },
};

#[test]
fn preserves_nonempty_owner() -> Result<(), &'static str> {
    use storage::NonEmpty;

    let bytes = Vec::with_capacity(4);
    let pointer = bytes.as_ptr();
    let (bytes, cause) = NonEmpty::try_new(bytes)
        .err()
        .ok_or("empty owner")?
        .into_parts();
    assert_eq!(cause, storage::Zero);
    assert_eq!((bytes.as_ptr(), bytes.capacity()), (pointer, 4));
    let (bytes, cause) = NonEmpty::try_resize(bytes, num::NonZero::<usize>::MAX, 0)
        .err()
        .ok_or("unrepresentable byte extent")?
        .into_parts();
    assert_eq!(cause, alloc::Error::Overflow);
    let bytes = NonEmpty::try_push(bytes, 1)
        .expect("reserved byte")
        .into_storage();
    let mut bytes = NonEmpty::try_resize(bytes, num::NonZero::<usize>::MIN.saturating_add(1), 2)
        .expect("reserved extent");
    write::Append::from(&mut bytes)
        .write_byte(3)
        .expect("reserved suffix");
    bytes[1] = 5;
    bytes.truncate(num::NonZero::<usize>::MIN);
    assert_eq!(bytes.len(), num::NonZero::<usize>::MIN);
    let bytes = bounded::Value::try_new(bytes)
        .map_err(|error| error.into_parts().1)
        .expect("bounded nonempty owner")
        .into_storage::<Vec<u8>>()
        .into_inner();
    assert_eq!(
        (bytes.as_ptr(), bytes.capacity(), bytes.as_slice()),
        (pointer, 4, &[1][..])
    );
    Ok(())
}

#[test]
fn grows_and_freezes() {
    let mut owned = Owned::<()>::default();
    let initial = num::NonZero::<u32>::MIN.saturating_add(4);
    assert_eq!(
        Tracker::fail_after(0, || owned.try_reserve(initial)),
        Err(alloc::Exhausted)
    );
    assert_eq!((owned.capacity(), owned.len()), (0, 0));
    owned.try_reserve(initial).expect("initial storage");
    assert!(
        write::raw::Slice::from(&mut owned)
            .write_slices([b"ex", b"act"])
            .is_ok()
    );
    assert!(
        write::raw::Slice::from(&mut owned)
            .write_slice(b"!")
            .is_err()
    );
    let pointer = owned.as_ptr();
    let ((), count) = Tracker::count(|| {
        owned
            .try_reserve(num::NonZero::<u32>::MIN.saturating_add(3))
            .expect("existing capacity");
    });
    assert_eq!(count, 0);
    let target = num::NonZero::<u32>::MIN.saturating_add(9);
    assert_eq!(
        Tracker::fail_after(0, || owned.try_reserve(target)),
        Err(alloc::Exhausted)
    );
    assert_eq!((owned.as_ptr(), owned.capacity()), (pointer, 5));
    assert_eq!(owned.as_ref(), b"exact");
    let ((), count) = Tracker::resizes(|| owned.try_reserve(target).expect("growth"));
    assert_eq!(count, 1);
    let pointer = owned.as_ptr();
    let (shared, count) = Tracker::count(|| {
        assert!(
            write::raw::Slice::from(&mut owned)
                .write_slices([b"t", b"ail"])
                .is_ok()
        );
        owned.freeze()
    });
    assert_eq!(count, 0);
    assert_eq!((shared.as_ref().as_ptr(), shared.resident()), (pointer, 10));
    assert_eq!(shared.as_ref(), b"exacttail");
}

#[test]
fn empty_owners_skip_alloc() {
    let (built, allocs) = Tracker::count(|| -> Result<_, storage::AllocError> {
        let empty = storage::Owned::<()>::default();
        let explicit = storage::Owned::try_with(0)?;
        Ok((empty, explicit))
    });
    assert_eq!(allocs, 0);
    let (empty, explicit) =
        (built).expect("all empty storage owners must initialize without allocation");
    for mut owner in [empty, explicit] {
        assert_eq!(owner.spare().remaining(), 0);
        assert!(owner.is_empty());
    }

    Capacity(8)
        .try_scope(|budget| {
            let (created, allocs) = Tracker::count(|| storage::Owned::try_allocate(&budget, 0));
            assert_eq!(allocs, 0);
            let owner =
                (created).expect("the empty resident owner must initialize without allocation");
            assert_eq!(owner.capacity(), 0);
            assert!(owner.is_empty());
            assert_eq!(budget.resident(), 0);
        })
        .expect("resident test domain must admit its budget");
}

#[test]
fn native_prefix() {
    Capacity(8)
        .try_scope(|budget| {
            let mut owned = storage::Owned::try_allocate(&budget, 8).expect("native storage");
            // SAFETY: native writes initialize exactly this suffix before completion.
            unsafe {
                buffer::raw::Target::spare(&mut owned)[0].write(b'a');
                buffer::raw::Target::complete(&mut owned, 1);
                buffer::raw::Target::complete(&mut owned, 0);
                buffer::raw::Target::spare(&mut owned)[0].write(b'b');
                buffer::raw::Target::complete(&mut owned, 1);
            }
            assert_eq!(owned.as_ref(), b"ab");
            buffer::raw::Target::truncate(&mut owned, 1);
            assert_eq!(buffer::raw::Target::capacity(&owned), 8);
            assert_eq!(
                storage::Shared::<resident::State<'_>>::from(owned).as_ref(),
                b"a"
            );
            assert_eq!(budget.resident(), 0);
        })
        .expect("domain");
}

#[test]
fn freezes_in_place() {
    Capacity(8)
        .try_scope(|budget| {
            {
                let (created, allocs) = Tracker::count(|| storage::Owned::try_allocate(&budget, 8));
                assert_eq!(allocs, 1);
                let mut owner = (created).expect("the measured resident owner must allocate once");
                let ptr = owner.as_ptr();
                let (shared, allocs) = Tracker::count(|| {
                    let mut spare = owner.spare();
                    spare
                        .write_slice(b"resident")
                        .expect("the payload must fit");
                    Commit::commit(spare);
                    owner
                        .try_compact()
                        .expect("the full owner must compact in place");
                    assert_eq!(owner.capacity(), 8);
                    storage::Shared::<resident::State<'_>>::from(owner)
                });
                assert_eq!(allocs, 0);
                assert_eq!(shared.as_ref().as_ptr(), ptr);
                assert_eq!(budget.resident(), 8);
                assert_eq!(shared.as_ref(), b"resident");
            }
            assert_eq!(budget.resident(), 0);

            {
                let owner =
                    storage::Owned::try_allocate(&budget, 8).expect("empty resident allocation");
                let shared = storage::Shared::<resident::State<'_>>::from(owner);
                assert!(shared.is_empty());
                assert_eq!(budget.resident(), 0);
            }

            let mut owner = (storage::Owned::try_allocate(&budget, 8))
                .expect("the compact-failure resident owner must allocate");
            let ptr = owner.as_ptr();
            // SAFETY: this live eight-byte allocation receives a disjoint
            // initialized four-byte prefix before publication.
            unsafe {
                owner
                    .as_mut_ptr()
                    .copy_from_nonoverlapping(b"part".as_ptr(), 4);
                buffer::raw::Target::set_len(&mut owner, 4);
            }
            let compact = Tracker::fail_after(0, || owner.try_compact());
            assert!(compact.is_err());
            assert_eq!(owner.as_ptr(), ptr);
            assert_eq!(&owner[..], b"part");
            assert_eq!(owner.capacity(), 8);
            assert_eq!(budget.resident(), 8);
            {
                let (shared, allocs) =
                    Tracker::count(|| storage::Shared::<resident::State<'_>>::from(owner));
                assert_eq!(allocs, 0);
                assert_eq!(shared.as_ref().as_ptr(), ptr);
                assert_eq!(shared.as_ref(), b"part");
                assert_eq!(shared.resident(), 8);
                assert_eq!(budget.resident(), 8);
            }
            assert_eq!(budget.resident(), 0);
        })
        .expect("resident test domain must admit its budget");
}

#[test]
fn fixed_scope() {
    let drops = Cell::new(Some(0));
    let mut domain = resident::Domain::new();
    let mut arena =
        provided::raw::Arena::<_, _, ()>::try_allocate(num::NonZero::<u32>::MIN.saturating_add(2))
            .expect("three fixed slots must allocate")
            .initialize(Context);
    let ((), activity) = Tracker::activity(|| {
        arena.scope(pin::Pin::new(&mut domain), |token, root, domain| {
            let budget = (domain.get_mut().try_budget(32, token.proof()))
                .expect("fresh budget must activate");
            let other = (budget.try_charge(7)).expect("test precondition");
            let vacant = (root.try_vacant()).expect("test precondition");
            let item = Item(*b"data", Counted(&drops));
            // SAFETY: Context's fixed layout is exactly this item's initialized four bytes.
            let source = unsafe { buffer::raw::Fixed::insert(vacant, item) };
            let shared = source.into_shared();
            let first = (shared.try_account(&budget)).expect("test precondition");
            let second = (first.try_clone()).expect("test precondition");
            assert_eq!(budget.resident(), 11);
            let first = storage::Shared::<resident::State<'_>>::from(first);
            let second = storage::Shared::<resident::State<'_>>::from(second);
            let view = backing::View::from_scoped(&first).expect("test precondition");
            let sibling = backing::View::from_scoped(&second).expect("test precondition");
            assert_eq!(first.resident(), 4);
            assert!(view.contains(&sibling));
            mem::forget(first);
            mem::forget(second);
            mem::forget(shared);
            mem::forget(other);
            let vacant = (root.try_vacant()).expect("test precondition");
            let item = Item(*b"more", Counted(&drops));
            // SAFETY: the same context retains this complete four-byte item's fixed layout.
            mem::forget(unsafe { buffer::raw::Fixed::insert(vacant, item) });
            let vacant = (root.try_vacant()).expect("test precondition");
            mem::forget(vacant);
        })
    });
    assert_eq!((activity.allocations, activity.deallocations), (0, 0));
    assert_eq!(drops.get(), Some(2));
    region::Token::scope_pinned(pin::Pin::new(&mut domain), |token, domain| {
        assert!(
            matches!(domain.get_mut().try_budget(32, token.proof()), Err(error) if error.retained.get() == 7)
        );
    });
    let (context, activity) = Tracker::activity(|| arena.into_context());
    assert_eq!((activity.allocations, activity.deallocations), (0, 1));
    let Context = context;
}

#[test]
fn exact_scope() {
    let drops = Cell::new(Some(0));
    let mut domain = resident::Domain::new();
    let mut arena = provided::raw::Arena::<_, _>::try_allocate(num::NonZero::<u32>::MIN)
        .expect("test precondition")
        .initialize(());
    for _ in 0..2 {
        let measured = Tracker::begin();
        arena.scope(pin::Pin::new(&mut domain), |token, root, domain| {
            let budget =
                (domain.get_mut().try_budget(4, token.proof())).expect("test precondition");
            {
                let vacant = (root.vacant()).expect("test precondition");
                let source = (vacant.try_insert(Item(*b"data", Counted(&drops)), 4))
                    .expect("buffer transition accepted");
                let held = (source.try_account(&budget)).expect("buffer transition accepted");
                assert_eq!(held.as_ref(), b"data");
                assert_eq!(budget.resident(), 4);
                assert!(!root.has_returned());
            }
            assert_eq!(budget.resident(), 0);
            let item = root.pop_returned().expect("last account returns its item");
            let vacant = root.vacant().expect("returned slot must be vacant");
            let source = vacant
                .try_insert(item, 4)
                .expect("buffer transition accepted");
            let held = source
                .try_account(&budget)
                .expect("buffer transition accepted");
            mem::forget(held);
        });
        let activity = measured.finish();
        assert_eq!((activity.allocations, activity.deallocations), (0, 0));
    }
    assert_eq!(drops.get(), Some(2));
    region::Token::scope_pinned(pin::Pin::new(&mut domain), |token, domain| {
        domain
            .get_mut()
            .try_budget(4, token.proof())
            .expect("required fixture outcome");
    });
}

#[test]
fn terminal_scope() {
    for limit in [0, 1, 2] {
        let drops = Cell::new(Some(0));
        let mut domain = resident::Domain::new();
        let mut arena = provided::raw::Arena::<_, _, ()>::try_allocate(
            num::NonZero::<u32>::MIN.saturating_add(1),
        )
        .expect("test precondition")
        .initialize(Context);
        let (result, activity) = Tracker::activity(|| {
            let mut state = (&mut arena, &mut domain);
            let result = region::Token::scope_pinned(pin::Pin::new(&mut state), |token, state| {
                let (arena, domain) = state.get_mut();
                let budget = domain.try_budget(8, token.proof()).expect("fresh budget");
                // SAFETY: this generation retains both the arena and its paying domain.
                let root = unsafe { arena.enter(limit) };
                for bytes in [*b"held", *b"live"] {
                    let vacant = root.try_vacant().expect("two resident slots");
                    let item = Item(bytes, Counted(&drops));
                    // SAFETY: Context projects this item's initialized four-byte extent.
                    let owner = unsafe { buffer::raw::Fixed::insert(vacant, item) };
                    let held = owner
                        .try_account(&budget)
                        .map_err(|rejected| rejected.into_parts().1)?;
                    mem::forget(held);
                }
                Ok::<_, account::Cause>(budget.resident())
            });
            assert_eq!(drops.get(), Some(0));
            // SAFETY: all generation loans ended; this exact paying domain remains live.
            unsafe { arena.refund_ended() };
            result
        });
        assert_eq!((activity.allocations, activity.deallocations), (0, 0));
        match limit {
            0 | 1 => assert!(matches!(
                result,
                Err(provided::account::Cause::Exhausted { count, limit: actual })
                    if count == limit && actual == limit
            )),
            _ => assert_eq!(result.expect("all fixed slots can be accounted"), 8),
        }
        assert_eq!(drops.get(), Some((limit + 1).min(2) as usize));
        region::Token::scope_pinned(pin::Pin::new(&mut domain), |token, domain| {
            domain
                .get_mut()
                .try_budget(8, token.proof())
                .expect("every retained charge was refunded");
        });
    }
}

#[test]
fn joined_scopes() {
    let drops = Cell::new(Some(0));
    let first = provided::raw::Arena::<_, _>::try_allocate(num::NonZero::<u32>::MIN)
        .expect("first arena")
        .initialize(());
    let second = provided::raw::Arena::<_, _>::try_allocate(num::NonZero::<u32>::MIN)
        .expect("second arena")
        .initialize(());
    let mut state = (resident::Domain::new(), (first, second));
    for round in 1..=2 {
        region::Token::scope_pinned(pin::Pin::new(&mut state), |token, state| {
            let (domain, arenas) = state.get_mut();
            let budget = domain
                .try_budget(8, token.proof())
                .expect("new accounting generation");
            // SAFETY: all issued roots stay in this generation; the terminal runs
            // before its original domain ends, with no remaining accessible owner.
            let (first, end1) = unsafe { arenas.0.enter_scope() };
            let (second, end2) = unsafe { arenas.1.enter_scope() };
            for root in [first, second] {
                let vacant = root.vacant().expect("one slot per arena");
                let owner = vacant
                    .try_insert(Item(*b"held", Counted(&drops)), 4)
                    .expect("buffer transition accepted");
                let held = owner
                    .try_account(&budget)
                    .expect("buffer transition accepted");
                let alias = held.try_clone().expect("proved clone");
                mem::forget(held);
                mem::forget(alias);
            }
            assert_eq!(budget.resident(), 8);
            for _item in end2 {}
            for _item in end1 {}
            assert_eq!(budget.resident(), 0);
            assert_eq!(drops.get(), Some(round * 2));
        });
    }
}
