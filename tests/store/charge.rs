use std::{
    cell::{Cell, UnsafeCell},
    hint,
    mem::MaybeUninit,
    num::NonZero,
    ptr,
};

use crate::common::{
    Access, Order, Quiescent,
    alloc::system::Tracker,
    buffer::{
        domain::Capacity,
        provided::{Error, Item, Native},
    },
};
use o3::buffer::{
    self, Residency as _,
    bytes::scope,
    hold::{self, limits::Bound, raw::Retain},
    raw::Freeze as _,
    resident,
    storage::{
        Shared,
        provided::{
            self, Arenas as _, Frozen as _, Mutable as _, Roots, account,
            native::{
                raw::{Retained, Ring},
                timer::Clock,
            },
            raw::{Arena, Paid},
        },
        range,
    },
};
use o3::mem::{credit, slot};
use o3::{base::cell::region, depot::heap::leased};

type Held<'d> = Shared<hold::Owner<'d>>;
type Registered<'d> = Shared<resident::State<'d>>;

#[test]
fn native_returns() -> Result<(), Error> {
    let mut arena = Arena::<(), _, Ring>::try_allocate(NonZero::<u16>::MIN.saturating_add(1))
        .map_err(Error::Allocation)?
        .initialize(Native([
            UnsafeCell::new(*b"abcd"),
            UnsafeCell::new(*b"wxyz"),
        ]));
    let mut domain = resident::Domain::new();
    (&mut arena, 2).scope(&mut domain, |seed, Roots(root), domain| {
        let budget = domain.try_budget(8, seed).map_err(Error::Budget)?;
        assert!(matches!(unsafe { root.select(2, 0) }, Err(error) if error.index == 2));
        {
            let pending = unsafe { root.select(0, 5) }.map_err(Error::NativeIndex)?;
            let Err((token, error)) = pending.publish() else {
                return Err(Error::SlotEmpty);
            };
            assert_eq!(
                (token.bid(), error.projected(), error.resident()),
                (0, 5, 4)
            );
            assert!(!root.is_full());
            assert!(!root.has_returned());
        }
        let [first, second] = [(0, 3, 4), (1, 4, 8)].map(|(bid, count, charged)| {
            // SAFETY: the same native owner transfers each distinct BID exactly once.
            let owner = unsafe { root.select(bid, count) }
                .map_err(Error::NativeIndex)?
                .publish()
                .map_err(|(_, error)| Error::Projection(error))?
                .into_inner()
                .bill::<Paid<()>>()
                .into_shared();
            let held = owner.try_account(budget).map_err(Error::Account)?;
            assert_eq!(budget.resident(), charged);
            Ok((owner, Registered::from(held)))
        });
        let (first, shared) = first?;
        let (second, other) = second?;
        assert_eq!(shared.as_ref(), b"abc");
        assert_eq!(other.as_ref(), b"wxyz");
        let (left, right) = (
            shared.as_ref().as_ptr_range(),
            other.as_ref().as_ptr_range(),
        );
        assert!(left.end <= right.start || right.end <= left.start);
        assert!(root.is_full());
        drop(first);
        drop(second);
        assert!(!root.has_returned());
        for (account, bid, charge) in [(other, 1, 4), (shared, 0, 0)] {
            drop(account);
            assert_eq!(budget.resident(), charge);
            assert_eq!(root.pop_returned().expect("returned").bid(), bid);
            assert!(!root.is_full());
        }
        assert!(root.pop_returned().is_none());
        Ok(())
    })
}

#[test]
fn issues_timer_tickets() {
    use leased::State;
    use o3::mem::quota;
    use provided::native::raw::Context as _;
    use std::array;
    use std::time::{Duration, Instant};

    let mut arenas = [1, 2, 32].map(|slots| {
        let native = Native([const { UnsafeCell::new([0; 4]) }; 2]);
        let timers = leased::Storage::try_new(slots).expect("timers");
        Arena::<(), _, Ring>::try_allocate(NonZero::<u16>::MIN.saturating_add(1))
            .expect("native arena")
            .initialize(Clock::<_, u8>::new((native, slots), timers))
    });
    let now = Instant::now();
    let later = now + Duration::from_secs(1);
    region::Seed::scope(&mut arenas, |_, [left, right, schedule]| {
        // SAFETY: each inactive arena owns its mapping throughout this generation.
        let (left, right, schedule) = unsafe { (left.enter(2), right.enter(2), schedule.enter(2)) };
        let clock = left.context();
        let (native, slots) = clock.state();
        assert_eq!((*slots, right.context().state().1), (1, 2));
        assert_eq!(clock.resident().get(), 4);
        assert_eq!(
            clock.buffer_ptr(1, clock.resident()),
            native.0[1].get().cast()
        );
        let far = left.reserve().expect("left");
        assert!(far.poll(now, 0, Duration::MAX).is_pending());
        let end = left.earliest().expect("clamped");
        assert!(end.checked_add(Duration::from_nanos(1)).is_none());

        let first = right.reserve().expect("first");
        let second = right.reserve().expect("second");
        assert!(right.reserve().is_none());
        assert!(ptr::eq(first.owner().context(), right.context()));
        assert!(first.poll(now, 1, ()).is_pending());
        assert!(first.poll(now, 1, now).is_ready());
        assert!(!first.is_armed());
        assert!(first.poll(now, 1, later).is_pending());
        first.set::<false>(now, 2);
        assert_eq!(right.earliest(), Some(later));

        second.set::<true>(now, 3);
        let mut quota = quota::Ledger::<()>::new(0);
        assert!(right.first_due(now, &quota).is_none());
        quota.reset(3);
        let (wake, mut budget) = right.first_due(now, &quota).expect("due");
        assert_eq!(wake, 3);
        assert!(second.is_armed());
        assert_eq!(second.clear(), State::Fired);
        assert_eq!(right.next_due(now, budget.take().expect("permit")), None);
        assert_eq!(
            right.next_due(later, budget.take().expect("permit")),
            Some(2)
        );
        drop(budget);
        assert_eq!(quota.remaining(), 1);
        assert!(first.poll(later, 4, Duration::MAX).is_ready());
        assert_eq!(first.clear(), State::Idle);

        second.set::<false>(later, 5);
        drop(second);
        assert_eq!(right.earliest(), None);
        let reused = right.reserve().expect("drop returned the slot");
        assert!(!reused.is_armed());
        assert!(reused.poll(now, 6, Duration::from_secs(1)).is_pending());
        assert!(reused.poll(now, 7, now).is_pending());
        assert_eq!(reused.clear(), State::Armed(later));
        let (owner, deadline) = far.remove();
        assert!(ptr::eq(owner.context(), clock));
        assert_eq!(deadline, Some(end));
        assert!(owner.reserve().is_some());

        quota.reset(16_384);
        let hot = Tracker::begin();
        let tickets = array::from_fn::<_, 32, _>(|_| schedule.reserve().expect("slot"));
        let mut model = [State::Idle; 32];
        let mut earliest = None;
        let mut random = 0x9e37_79b9_7f4a_7c15_u64;
        for step in 0..16_384 {
            random ^= random << 7;
            random ^= random >> 9;
            let i = random as usize & 31;
            match random >> 61 {
                0..=3 => {
                    let due = now + Duration::from_nanos(random.rotate_left(23) & 127);
                    tickets[i].set::<true>(due, i as u8);
                    model[i] = State::Armed(due);
                }
                4 | 5 => {
                    assert_eq!(tickets[i].clear(), model[i]);
                    model[i] = State::Idle;
                }
                _ => {
                    if let Some((due, index)) = earliest {
                        let (wake, _) = schedule.first_due(due, &quota).expect("due");
                        assert_eq!(usize::from(wake), index);
                        model[index] = State::Fired;
                    }
                }
            }
            earliest = model
                .iter()
                .enumerate()
                .filter_map(|(index, state)| match state {
                    State::Armed(due) => Some((*due, index)),
                    State::Fired | State::Idle => None,
                })
                .min();
            assert_eq!(schedule.earliest(), earliest.map(|(due, _)| due));
            if step & 255 == 0 {
                for (ticket, state) in tickets.iter().zip(&model) {
                    assert_eq!(ticket.is_armed(), *state != State::Idle);
                }
            }
        }
        for (ticket, state) in tickets.into_iter().zip(model) {
            let due = match state {
                State::Armed(due) => Some(due),
                State::Fired | State::Idle => None,
            };
            assert_eq!(ticket.remove().1, due);
        }
        hot.finish().assert_idle();
    });
    for arena in &mut arenas {
        // SAFETY: every native loan and timer ticket ended within the generation.
        unsafe { arena.refund_ended() };
    }
}

#[test]
fn reclaims_pool() {
    let order = Cell::new(Some(0));
    let native = Native([const { UnsafeCell::new([0; 4]) }; 2]);
    let pool = (native, Order(&order, 2));
    let timers = leased::Storage::try_new(1).expect("timers");
    let init = Arena::<(), _, Ring>::try_allocate(NonZero::<u16>::MIN.saturating_add(1))
        .expect("native arena");
    let pair = Retained::new(Order(&order, 3), pool, Access);
    let (pair, cause) = pair
        .try_release(Err("setup"))
        .err()
        .expect("setup")
        .into_parts();
    assert_eq!(cause, "setup");
    let mut pair = pair.install::<_, ()>(init, Order(&order, 1), timers);
    let (owner, backing) = pair.parts_mut(Access);
    let address = ptr::from_ref(backing.context());
    (backing, 2).scope(owner, |_, Roots(root), owner| {
        assert!(ptr::eq(root.context(), address));
        drop(root.reserve().expect("timer slot"));
        owner.1 = 4;
    });
    let (pair, cause) = pair
        .try_release(Err("busy"))
        .err()
        .expect("retry")
        .into_parts();
    assert_eq!(cause, "busy");
    assert_eq!(order.get(), Some(0));
    let (owner, arena) = pair.release(Quiescent);
    assert!(ptr::eq(arena.context(), address));
    drop(owner);
    let pool = arena.into_pool();
    assert_eq!(order.get(), Some(41));
    drop(pool);
    assert_eq!(order.get(), Some(412));
}

#[test]
fn projected_prefix() {
    Item::try_scope(|mut unique, _, arena| {
        let pointer = unique.as_ptr();
        let mut prefix = unique
            .try_take(NonZero::<usize>::MIN.saturating_add(2))
            .expect("three-byte prefix");
        for (amount, expected) in [(1, b"xa".as_slice()), (2, b"")] {
            prefix = region::Seed::scope(&mut (), |seed, ()| {
                let owner = scope::Owner::new(prefix, seed);
                let (_, _, rest) = owner
                    .view()
                    .try_split_at(NonZero::new(amount).expect("positive"))
                    .expect("prefix");
                owner.project(rest)
            });
            assert_eq!(prefix.as_ref(), expected);
            if amount == 1 {
                assert_eq!(prefix.as_ref().as_ptr(), pointer.wrapping_add(1));
            }
        }
        assert!(!arena.has_returned());
        assert_eq!(unique.as_ref(), b"ctly");
        drop(unique);
        assert!(arena.has_returned());
    })
    .expect("provided prefix projection");
}

#[test]
fn chunks_preserve_owner() {
    Item::try_scope(|mut unique, budget, arena| {
        let start = unique.as_ptr();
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
        assert!(unique.is_empty());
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
    let mut arena = Arena::<[u8; 0]>::try_allocate(NonZero::<u32>::MIN)
        .expect("one slot")
        .initialize(());
    arena.scope(
        &mut resident::Domain::new(),
        |seed, Roots(arena), domain| {
            let budget = domain.try_budget(0, seed).expect("empty budget");
            let empty = arena
                .vacant()
                .expect("vacant")
                .try_insert([], 0)
                .expect("empty item")
                .bill::<Paid<()>>()
                .into_shared()
                .try_account(budget)
                .expect("empty prefix");
            let empty = Registered::from(empty);
            assert_eq!(arena.pop_returned(), Some([]));
            assert!(empty.is_empty());
        },
    );
}

#[test]
fn keeps_foreign_charge() {
    let mut arena = Arena::<_>::try_allocate(NonZero::<u32>::MIN)
        .expect("one slot")
        .initialize(());
    let mut domains = (resident::Domain::new(), resident::Domain::new());
    arena.scope(&mut domains, |seed, Roots(arena), (first, second)| {
        let (left, right) = seed.split();
        let first = first.try_budget(1, left).expect("first payer");
        let second = second.try_budget(1, right).expect("other payer");
        let source = arena
            .vacant()
            .expect("slot")
            .try_insert([7], 1)
            .expect("item")
            .bill::<Paid<()>>()
            .into_shared();
        let account = Tracker::assert_idle(|| source.try_account(first)).expect("first payer");
        assert_eq!(account.as_ref(), &[7]);
        let view = buffer::View::new(&source);
        let mut out = MaybeUninit::<Held>::uninit();
        for (limit, accepted) in [(1, true), (0, false)] {
            let alias =
                Retain::try_share(view, first, Bound::new(limit), slot::Vacant::new(&mut out))
                    .expect("existing edge")
                    .continue_value();
            assert_eq!(
                alias.as_ref().map(|view| view.as_ref().as_ptr()),
                accepted.then_some(account.as_ref().as_ptr())
            );
            assert_eq!((first.resident(), second.resident()), (1, 0));
        }
        assert_eq!(view.as_slice(), &[7]);
        drop(account);
        assert_eq!((first.resident(), second.resident()), (0, 0));
        let owner =
            Tracker::assert_idle(|| Retain::try_retain(view, first, slot::Vacant::new(&mut out)))
                .expect("retry")
                .into_inner();
        assert_eq!(owner.as_ref().as_ptr(), source.as_ref().as_ptr());
        assert_eq!((first.resident(), second.resident()), (1, 0));
        drop(source);
        assert!(!arena.has_returned());
        assert_eq!(owner.as_ref(), &[7]);
        drop(owner);
        assert_eq!((first.resident(), second.resident()), (0, 0));
        assert!(matches!(arena.pop_returned(), Some([7])));
        assert!(!arena.has_returned());
    });
}

#[test]
fn reuses_capped() {
    Item::try_scope(|unique, budget, arena| {
        let source = Item::try_bound(unique.into_shared()).expect("bounded");
        let pointer = source.as_ref().as_ptr();
        let bound = buffer::View::new(&source);
        let mut first = MaybeUninit::<Held>::uninit();
        let address = first.as_ptr();
        let out = Retain::try_share(bound, budget, Bound::new(6), slot::Vacant::new(&mut first))
            .expect("cap")
            .break_value()
            .expect("fresh charge exceeds cap");
        assert_eq!(budget.resident(), 0);
        let copy = Retain::try_copy(bound, budget, out).expect("copy after decline");
        assert_eq!(ptr::from_ref(&*copy), address);
        assert_eq!(copy.as_ref(), b"exactly");
        assert_ne!(copy.as_ref().as_ptr(), pointer);
        assert_eq!(budget.resident(), 7);
        let (copy, out) = copy.take();
        drop(copy);
        assert_eq!(budget.resident(), 0);
        {
            let _charge = budget.any().try_charge(1).expect("competing charge");
            let (mut out, cause) = Retain::try_share(bound, budget, Bound::new(8), out)
                .err()
                .expect("registration over budget")
                .into_parts();
            assert_eq!(out.as_mut_ptr().cast_const(), address);
            let error = credit::Error {
                requested: NonZero::<usize>::MIN.saturating_add(6),
                available: 6,
            };
            assert_eq!(cause, hold::Error::Account(account::Cause::Budget(error)));
            assert_eq!(
                Retain::try_copy(bound, budget, out).err(),
                Some(hold::Error::Resident(resident::AllocError::Budget(error)))
            );
            assert_eq!(budget.resident(), 1);
        }
        let first = Retain::try_share(bound, budget, Bound::new(7), slot::Vacant::new(&mut first))
            .expect("fresh")
            .continue_value()
            .expect("admitted");
        assert_eq!(first.as_ref().as_ptr(), pointer);
        let bound = bound.try_get(1..4).expect("interior range");
        let mut last = MaybeUninit::<Held>::uninit();
        let out = Retain::try_share(bound, budget, Bound::new(6), slot::Vacant::new(&mut last))
            .expect("used cap")
            .break_value()
            .expect("existing charge exceeds cap");
        let last = Retain::try_share(bound, budget, Bound::new(7), out)
            .expect("reuse")
            .continue_value()
            .expect("accounted");
        drop(first);
        assert_eq!(budget.resident(), 7);
        assert_eq!(last.as_ref(), b"xac");
        assert_eq!(last.as_ref().as_ptr(), pointer.wrapping_add(1));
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
        let source = Shared::try_copy(b"payload").expect("source backing");
        let _charge = budget.try_charge(1).expect("other backing");
        let bound = buffer::View::new(&source);
        let mut held = MaybeUninit::<Held>::uninit();
        let out = Retain::try_share(bound, budget, Bound::new(7), slot::Vacant::new(&mut held))
            .expect("full ceiling")
            .break_value()
            .expect("short by one");
        let held = Retain::try_share(bound, budget, Bound::new(8), out)
            .expect("legacy")
            .continue_value()
            .expect("full ceiling fits");
        assert_eq!(held.as_ref().as_ptr(), source.as_ref().as_ptr());
        assert_eq!(budget.resident(), 1);
        let empty = bound.try_get(0..0).expect("empty range");
        assert_eq!(NonZero::new(empty.len()), None);
        let mut output = MaybeUninit::<Held>::uninit();
        let empty = Tracker::assert_idle(|| {
            Retain::try_share(empty, budget, Bound::new(8), slot::Vacant::new(&mut output))
        });
        let empty = empty
            .expect("empty cap")
            .continue_value()
            .expect("raw empty retention");
        assert!(empty.as_ref().is_empty());
        assert_eq!(budget.resident(), 1);
    });
}

#[test]
fn shares_proved_charge() {
    Item::try_scope(|unique, budget, arena| {
        let source = unique.into_shared();
        let full = budget.any().try_charge(7).expect("full budget");
        let expected = range::Error::new(6..8, 7);
        let error = source.try_get(6..8, budget).err();
        assert_eq!(error, Some(account::Error::Range(expected)));
        drop(full);
        let prefix = {
            let held = source.try_account(budget).expect("first charge");
            let again = source.try_get(1..4, budget).expect("reuse charge");
            assert_eq!(again.as_ref(), b"xac");
            drop(again);
            assert_eq!(budget.resident(), 7);
            let clone = held.try_clone().expect("account edge");
            buffer::View::new(&clone)
                .try_get(0..3)
                .expect("prefix")
                .try_retain()
                .expect("retain prefix")
        };
        assert_eq!(budget.resident(), 7);
        assert_eq!(prefix.as_ref(), b"exa");
        assert!(!arena.has_returned());
        drop(prefix);
        assert_eq!(budget.resident(), 0);
        assert!(!arena.has_returned());
        let held = Registered::from(source.try_account(budget).expect("register again"));
        let clone = held.try_clone().expect("registered edge");
        assert_eq!(held.as_ref().as_ptr_range(), clone.as_ref().as_ptr_range());
        drop(clone);
        drop(source);
        assert!(!arena.has_returned());
        assert_eq!(budget.resident(), 7);
        assert_eq!(held.as_ref(), b"exactly");
        assert_eq!(held.resident(), 7);
    })
    .expect("provided charge fixture");
}

#[test]
fn copies_bounded_retention() {
    Item::try_scope(|unique, budget, _| {
        let source = Item::try_bound(unique.into_shared()).expect("bounded");
        let view = buffer::View::new(&source);
        let logical = NonZero::new(view.len()).expect("nonempty");
        assert!(!hint::black_box(hold::Policy::new(usize::MAX, 0)).can_share(logical, &view));
        let mut field = MaybeUninit::<Registered>::uninit();
        let copy = Retain::try_copy(view, budget, slot::Vacant::new(&mut field)).expect("copy");
        assert_eq!(copy.as_ref(), source.as_ref());
        assert_ne!(copy.as_ref().as_ptr(), source.as_ref().as_ptr());
        assert_eq!(copy.resident(), 7);
        let (copy, out) = copy.take();
        drop(copy);
        assert_eq!(budget.resident(), 0);
        let held = Retain::try_retain(view, budget, out).expect("reuse vacancy");
        assert_eq!(held.as_ref().as_ptr(), source.as_ref().as_ptr());
        assert_eq!(held.resident(), 7);
    })
    .expect("provided charge fixture");
}

#[test]
fn keeps_registration() {
    use buffer::write::consume::Consume as _;

    Item::try_scope(|unique, budget, arena| {
        let mut selected = {
            let source = Item::try_bound(unique.into_shared()).expect("bounded");
            let pointer = source.as_ref().as_ptr();
            let view = buffer::View::new(&source);
            let head = view.get(0..2).expect("two-byte header").as_slice();
            assert_eq!(head, b"ex");
            assert_eq!(head.as_ptr(), pointer);
            let mut out = MaybeUninit::<Registered>::uninit();
            let held =
                Retain::try_retain(view, budget, slot::Vacant::new(&mut out)).expect("retain");
            let clone = held.try_clone().expect("registered edge");
            let selected = clone.project(1..4).expect("buffer transition accepted");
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
    let mut domain = resident::Domain::new();
    let mut arena = Arena::<(), _, Ring>::try_allocate(NonZero::<u16>::MIN.saturating_add(1))
        .expect("two independent slots")
        .initialize(Native([
            UnsafeCell::new(*b"held"),
            UnsafeCell::new(*b"live"),
        ]));
    (&mut arena, 1).scope(&mut domain, |seed, Roots(root), domain| {
        let budget = domain.try_budget(8, seed).expect("fresh budget");
        let [first, second] = [0, 1].map(|bid| {
            unsafe { root.select(bid, 4) }
                .expect("native slot")
                .publish()
                .map_err(|(_, error)| error)
                .expect("four bytes")
                .into_inner()
                .bill::<Paid<()>>()
                .into_shared()
        });
        let held = first.try_account(budget).expect("first registration");
        let alias = held.try_clone().expect("same registration");
        let full = account::Cause::Exhausted { count: 1, limit: 1 };
        let empty = second.try_get(0..0, budget).expect("empty selection");
        assert!(empty.as_ref().is_empty());
        assert_eq!(empty.resident(), 0);
        assert_eq!(second.try_account(budget).err(), Some(full));
        let view = buffer::View::new(&second);
        let mut field = MaybeUninit::<Held>::uninit();
        let address = field.as_ptr();
        let field = slot::Vacant::new(&mut field);
        let (out, cause) = Retain::try_share(view, budget, Bound::new(0), field)
            .err()
            .expect("registration limit precedes cap")
            .into_parts();
        assert_eq!(cause, hold::Error::Account(full));
        let copy = Retain::try_copy(view, budget, out).expect("copy after exhaustion");
        assert_eq!(ptr::from_ref(&*copy), address);
        assert_eq!(copy.as_ref(), b"live");
        assert_ne!(copy.as_ref().as_ptr(), view.as_slice().as_ptr());
        assert_eq!(budget.resident(), 8);
        drop(copy);
        drop(held);
        assert_eq!(budget.resident(), 4);
        assert_eq!(second.try_account(budget).err(), Some(full));
        drop(alias);
        assert_eq!(budget.resident(), 0);
        assert!(!root.has_returned());
        let held = second.try_account(budget).expect("reuse registration");
        assert_eq!(budget.resident(), 4);
        drop(held);
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn rejects_without_refund() {
    Item::try_scope(|unique, budget, arena| {
        let source = Item::try_bound(unique.into_shared()).expect("bounded");
        let mut out = MaybeUninit::<Registered>::uninit();
        let view = buffer::View::new(&source);
        let held = Retain::try_retain(view, budget, slot::Vacant::new(&mut out))
            .expect("registered retention")
            .into_inner();
        let pointer = held.as_ref().as_ptr();
        drop(source);
        let Err(rejected) = held.project(7..8) else {
            panic!("range exceeds registration");
        };
        let (held, error) = rejected.into_parts();
        assert_eq!(error, range::Error::new(7..8, 7));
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
    use buffer::bytes::bounded::{self, raw::Input};

    Item::try_scope(|unique, budget, arena| {
        let held = {
            let proof = unsafe { Input::new(unique) };
            let mut source = bounded::Value::from(proof);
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
    let source = Shared::try_from(&mut bytes).expect("vector");
    let clone = Tracker::assert_idle(|| source.try_clone()).expect("vector edge");
    let sibling = Registered::from(clone);
    assert_eq!(
        source.as_ref().as_ptr_range(),
        sibling.as_ref().as_ptr_range()
    );
    assert_eq!(source.resident(), sibling.resident());
    drop(source);
    let sibling = Tracker::assert_idle(|| sibling.try_detach()).expect("sole owner");
    assert_eq!(sibling.as_ref(), b"payload");
}

#[test]
fn clones_allocation() {
    Capacity(14).scope(|budget| {
        let budget = budget.any();
        let source = resident::Exact::try_slices(budget, [b"payload"])
            .expect("first")
            .into_shared();
        let sibling = Tracker::assert_idle(|| source.try_clone()).expect("clone");
        let foreign = resident::Exact::try_slices(budget, [b"payload"])
            .expect("second")
            .into_shared();
        let left = source.as_ref().as_ptr_range();
        let other = foreign.as_ref().as_ptr_range();
        assert_eq!(left, sibling.as_ref().as_ptr_range());
        assert!(left.end <= other.start || other.end <= left.start);
        assert_eq!(source.resident(), 7);
        drop(foreign);
        drop(source);
        assert_eq!(budget.resident(), 7);
        assert_eq!(sibling.as_ref(), b"payload");
        drop(sibling);
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn tracks_dispatch() {
    Item::try_scope(|unique, budget, arena| {
        let pointer = unique.as_ptr();
        let value = Item::try_bound(unique).expect("bounded");
        let mut packet = region::Seed::scope(&mut (), |seed, ()| {
            let turn = provided::raw::Turn::new(value, ());
            let owner = scope::Owner::new(turn, seed);
            let (_, _, rest) = owner
                .view()
                .try_split_at(NonZero::<usize>::MIN)
                .expect("first byte");
            owner.project(rest)
        });
        let seven = NonZero::<usize>::MIN.saturating_add(6);
        Capacity(6).rejects(packet.try_take(seven), 7);
        let held = {
            let mut head = packet.try_take(NonZero::<usize>::MIN).expect("one byte");
            assert_eq!(head.as_ref(), b"x");
            head.as_mut()[0] = b'X';
            head.freeze().get(()).try_account(budget).expect("charge")
        };
        assert_eq!(held.as_ref().as_ptr(), pointer.wrapping_add(1));
        assert_eq!(held.as_ref(), b"X");
        assert_eq!(packet.into_inner(()).as_ref(), b"actly");
        assert!(!arena.has_returned());
        assert_eq!(budget.resident(), 7);
        drop(held);
        assert!(arena.has_returned());
    })
    .expect("dispatch loan");
}
