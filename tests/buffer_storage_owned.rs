pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, mem, num, pin};

use common::{
    Counted,
    alloc::system::Tracker,
    buffer::{
        domain::Capacity,
        provided::scope::{Context, Item, Scoped as _},
    },
};
use o3::{
    alloc,
    base::{Zero, cell::region},
    buffer::{
        self, Residency as _,
        bytes::bounded,
        resident,
        storage::{self, Owned, Shared, provided, provided::account},
        write::{self, Commit, Sink as _, SpareExt as _, consume},
    },
};

#[test]
fn preserves_nonempty_owner() {
    use storage::NonEmpty;

    let bytes = Vec::with_capacity(4);
    let pointer = bytes.as_ptr();
    let (mut bytes, cause) = NonEmpty::try_new(bytes)
        .err()
        .expect("empty owner")
        .into_parts();
    assert_eq!(cause, Zero);
    assert_eq!((bytes.as_ptr(), bytes.capacity()), (pointer, 4));
    let mut out = write::Append::new(&mut bytes);
    assert_eq!(out.try_fill(usize::MAX, 0), Err(alloc::Error::Overflow));
    out.write_byte(1).expect("reserved byte");
    out.try_fill(1, 2).expect("reserved extent");
    out.write_byte(3).expect("reserved suffix");
    let mut bytes = NonEmpty::try_new(bytes).expect("initialized owner");
    bytes[1] = 5;
    assert_eq!(bytes.len(), num::NonZero::<usize>::MIN.saturating_add(2));
    let bytes = bounded::Value::try_new(bytes)
        .map_err(|error| error.into_parts().1)
        .expect("bounded nonempty owner")
        .into_storage::<Vec<u8>>()
        .into_inner();
    assert_eq!(
        (bytes.as_ptr(), bytes.capacity(), bytes.as_slice()),
        (pointer, 4, &[1, 5, 3][..])
    );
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
    write::raw::Slice::from(&mut owned)
        .write_slices([b"ex", b"act"])
        .expect("fill");
    Capacity(0).rejects(write::raw::Slice::from(&mut owned).write_slice(b"!"), 1);
    let pointer = owned.as_ptr();
    let less = num::NonZero::<u32>::MIN.saturating_add(3);
    Tracker::assert_idle(|| owned.try_reserve(less)).expect("existing capacity");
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
    let shared = Tracker::assert_idle(|| {
        write::raw::Slice::from(&mut owned)
            .write_slices([b"t", b"ail"])
            .expect("tail");
        owned.freeze()
    });
    assert_eq!((shared.as_ref().as_ptr(), shared.resident()), (pointer, 10));
    assert_eq!(shared.as_ref(), b"exacttail");
}

#[test]
fn rewrites_suffix() {
    let mut owner = Owned::try_with(3).expect("original allocation");
    owner.write_slice(b"abc").expect("initial prefix");
    let end = num::NonZero::<u32>::MIN.saturating_add(6);
    let mut rewrite = storage::Rewrite::try_new(&mut owner, end).expect("grow to seven");
    rewrite.prefix()[0] = b'A';
    rewrite.try_move(1..3).expect("move to the end");
    rewrite.try_keep(0).expect("empty range");
    assert!(rewrite.try_keep(2).is_err());
    assert_eq!(rewrite.try_commit(), consume::Error::check(5usize, 3));
    assert_eq!(owner.as_ref(), b"Abc");

    let mut rewrite = storage::Rewrite::try_new(&mut owner, end).expect("reuse reserve");
    rewrite.try_move(1..3).expect("move to the end");
    rewrite.try_prepend(b"XY").expect("close the gap");
    rewrite.try_commit().expect("contiguous result");
    let complete = b"AbcXYbc";
    assert_eq!(owner.as_ref(), complete);

    let mut rewrite = storage::Rewrite::try_new(&mut owner, end).expect("same extent");
    rewrite.try_move(0..6).expect("overlapping shift");
    rewrite.try_keep(1).expect("unchanged first byte");
    rewrite.try_commit().expect("shifted result");
    assert_eq!(owner[0], complete[0]);
    assert_eq!(&owner[1..], &complete[..6]);
}

#[test]
fn moves_prefix() {
    let (owned, build) = Tracker::activity(|| Owned::try_with(8));
    let owned = owned.expect("plain heap");
    let pointer = owned.as_ptr();
    let mut owned = storage::NonEmpty::try_from((owned, b"us")).expect("short prefix");
    let mut spare = write::raw::Spare::from(&mut owned);
    spare.write_slice(b"ed").expect("suffix");
    Commit::commit(spare);
    let shared = Tracker::assert_idle(|| storage::NonEmpty::<storage::Shared>::from(owned));
    assert_eq!(shared.as_ptr(), pointer);
    assert_eq!(shared.as_ref(), b"used");
    assert_eq!(shared.resident(), 8);
    let release = Tracker::begin();
    drop(shared);
    release.assert_freed(1, build.allocated_bytes);
}

#[test]
fn empty_owners_skip_alloc() {
    let owners =
        Tracker::assert_idle(|| [Owned::default(), Owned::try_with(0).expect("zero capacity")]);
    for mut owner in owners {
        assert_eq!(owner.spare().remaining(), 0);
        assert!(owner.is_empty());
    }

    Capacity(8).scope(|budget| {
        let owner = Tracker::assert_idle(|| Owned::try_allocate(budget.any(), 0)).expect("empty");
        assert_eq!(owner.capacity(), 0);
        assert!(owner.is_empty());
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn native_prefix() {
    Capacity(8).scope(|budget| {
        let budget = budget.any();
        let mut owned = storage::Owned::try_allocate(budget, 8).expect("native storage");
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
    });
}

#[test]
fn freezes_in_place() {
    Capacity(8).scope(|budget| {
        let budget = budget.any();
        for (bytes, charge) in [(b"resident".as_slice(), 8), (b"", 0), (b"part", 8)] {
            let (created, allocs) = Tracker::count(|| Owned::try_allocate(budget, 8));
            assert_eq!(allocs, 1);
            let mut owner = created.expect("resident");
            let ptr = owner.as_ptr();
            let (shared, allocs) = Tracker::count(|| {
                if bytes.len() == 8 {
                    let mut spare = owner.spare();
                    spare.write_slice(bytes).expect("full");
                    Commit::commit(spare);
                    owner.try_compact().expect("in place");
                } else if !bytes.is_empty() {
                    // SAFETY: this live eight-byte allocation receives a disjoint
                    // initialized four-byte prefix before publication.
                    unsafe {
                        owner
                            .as_mut_ptr()
                            .copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
                        buffer::raw::Target::set_len(&mut owner, bytes.len());
                    }
                    let result = Tracker::fail_after(0, || owner.try_compact());
                    assert_eq!(result, Err(alloc::Exhausted));
                    assert_eq!(owner.as_ptr(), ptr);
                    assert_eq!(&owner[..], bytes);
                    assert_eq!(budget.resident(), 8);
                }
                assert_eq!(owner.capacity(), 8);
                Shared::<resident::State<'_>>::from(owner)
            });
            assert_eq!(allocs, 0);
            assert_eq!(shared.as_ref(), bytes);
            assert_eq!(shared.is_empty(), bytes.is_empty());
            if charge != 0 {
                assert_eq!(shared.as_ref().as_ptr(), ptr);
            }
            assert_eq!((shared.resident(), budget.resident()), (charge, charge));
            drop(shared);
            assert_eq!(budget.resident(), 0);
        }
    });
}

#[test]
fn fixed_scope() {
    let drops = Cell::new(Some(0));
    let mut domain = resident::Domain::new();
    let mut arena =
        provided::raw::Arena::<_, _, ()>::try_allocate(num::NonZero::<u32>::MIN.saturating_add(2))
            .expect("three fixed slots must allocate")
            .initialize(Context);
    let measured = Tracker::begin();
    arena.scope(pin::Pin::new(&mut domain), |seed, root, domain| {
        let budget = domain.get_mut().try_budget(32, seed).expect("budget");
        let other = budget.any().try_charge(7).expect("separate charge");
        let vacant = root.try_vacant().expect("first");
        let item = Item(*b"data", Counted(&drops));
        // SAFETY: Context's fixed layout is exactly this item's initialized four bytes.
        let source = unsafe { buffer::raw::Fixed::insert(vacant, item) };
        let shared = source.bill::<provided::raw::Paid<()>>().into_shared();
        let first = shared.try_account(budget).expect("account");
        let second = first.try_clone().expect("retain");
        assert_eq!(budget.resident(), 11);
        let [first, second] = [first, second].map(Shared::<resident::State<'_>>::from);
        assert_eq!(first.resident(), 4);
        assert_eq!(
            first.as_ref().as_ptr_range(),
            second.as_ref().as_ptr_range()
        );
        mem::forget((first, second, shared, other));
        let vacant = root.try_vacant().expect("second");
        let item = Item(*b"more", Counted(&drops));
        // SAFETY: the same context retains this complete four-byte item's fixed layout.
        mem::forget(unsafe { buffer::raw::Fixed::insert(vacant, item) });
        mem::forget(root.try_vacant().expect("third"));
    });
    measured.finish().assert_idle();
    assert_eq!(drops.get(), Some(2));
    region::Seed::scope(&mut domain, |seed, domain| {
        assert!(matches!(domain.try_budget(32, seed), Err(error) if error.retained.get() == 7));
    });
    let &Context = arena.context();
    assert_eq!(Tracker::counts(|| drop(arena)).1, [0, 1]);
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
        arena.scope(pin::Pin::new(&mut domain), |seed, root, domain| {
            let budget = domain.get_mut().try_budget(4, seed).expect("budget");
            let mut item = Item(*b"data", Counted(&drops));
            for forget in [false, true] {
                let vacant = root.vacant().expect("vacancy");
                let source = vacant.try_insert(item, 4).expect("insert");
                let held = source
                    .bill::<provided::raw::Paid<()>>()
                    .into_shared()
                    .try_account(budget)
                    .expect("account");
                if forget {
                    mem::forget(held);
                    break;
                }
                assert_eq!(held.as_ref(), b"data");
                assert_eq!(budget.resident(), 4);
                assert!(!root.has_returned());
                drop(held);
                assert_eq!(budget.resident(), 0);
                item = root.pop_returned().expect("last account returns item");
            }
        });
        measured.finish().assert_idle();
    }
    assert_eq!(drops.get(), Some(2));
    region::Seed::scope(&mut domain, |seed, domain| {
        domain.try_budget(4, seed).expect("refunded");
    });
}

#[test]
fn full_width() {
    let drops = Cell::new(Some(0));
    let cases = common::Cases::try_read().expect("O3_TEST_CASES");
    let capacity = num::NonZero::new(cases.limit(65537) as u32).expect("capacity");
    let mut arena = provided::raw::Arena::<_, _, ()>::try_allocate(capacity)
        .expect("fixed arena")
        .initialize(Context);
    arena.scope(pin::Pin::new(&mut ()), |_, root, _| {
        for _ in 0..capacity.get() {
            let vacant = root.try_vacant().expect("admitted slot");
            let item = Item(*b"wide", Counted(&drops));
            drop(unsafe { buffer::raw::Fixed::insert(vacant, item) });
        }
        assert!(matches!(root.try_vacant(), Err(full) if full.capacity == capacity));
    });
    assert_eq!(drops.get(), Some(capacity.get() as usize));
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
        let measured = Tracker::begin();
        let mut state = (&mut arena, &mut domain);
        let result = region::Seed::scope(&mut state, |seed, (arena, domain)| {
            let budget = domain.try_budget(8, seed).expect("fresh budget");
            // SAFETY: this generation retains both the arena and its paying domain.
            let root = unsafe { arena.enter(limit) };
            for bytes in [*b"held", *b"live"] {
                let vacant = root.try_vacant().expect("two resident slots");
                let item = Item(bytes, Counted(&drops));
                // SAFETY: Context projects this item's initialized four-byte extent.
                let owner = unsafe { buffer::raw::Fixed::insert(vacant, item) };
                let held = owner
                    .bill::<provided::raw::Paid<()>>()
                    .into_shared()
                    .try_account(budget)?;
                mem::forget(held);
            }
            Ok::<_, account::Cause>(budget.resident())
        });
        assert_eq!(drops.get(), Some(0));
        // SAFETY: all generation loans ended; this exact paying domain remains live.
        unsafe { arena.refund_ended() };
        measured.finish().assert_idle();
        let expected = match limit {
            0 | 1 => Err(account::Cause::Exhausted {
                count: limit,
                limit,
            }),
            _ => Ok(8),
        };
        assert_eq!(result, expected);
        assert_eq!(drops.get(), Some((limit + 1).min(2) as usize));
        region::Seed::scope(&mut domain, |seed, domain| {
            domain.try_budget(8, seed).expect("refunded");
        });
    }
}

#[test]
fn joined_scopes() {
    let drops = Cell::new(Some(0));
    let arenas = [(); 2].map(|()| {
        provided::raw::Arena::<_, _>::try_allocate(num::NonZero::<u32>::MIN)
            .expect("arena")
            .initialize(())
    });
    let mut state = (resident::Domain::new(), arenas);
    for round in 1..=2 {
        region::Seed::scope(&mut state, |seed, (domain, [first, second])| {
            let budget = domain.try_budget(8, seed).expect("generation");
            // SAFETY: all issued roots stay in this generation; the terminal runs
            // before its original domain ends, with no remaining accessible owner.
            let (first, end1) = unsafe { first.enter_scope() };
            let (second, end2) = unsafe { second.enter_scope() };
            for root in [first, second] {
                let vacant = root.vacant().expect("one slot per arena");
                let owner = vacant
                    .try_insert(Item(*b"held", Counted(&drops)), 4)
                    .expect("buffer transition accepted");
                let held = owner
                    .bill::<provided::raw::Paid<()>>()
                    .into_shared()
                    .try_account(budget)
                    .expect("buffer transition accepted");
                let alias = held.try_clone().expect("proved clone");
                mem::forget((held, alias));
            }
            assert_eq!(budget.resident(), 8);
            for _item in end2 {}
            for _item in end1 {}
            assert_eq!(budget.resident(), 0);
            assert_eq!(drops.get(), Some(round * 2));
        });
    }
}
