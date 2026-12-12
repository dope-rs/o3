use crate::{
    buffer::{self, hold::Charge, segments},
    depot::arena::linked,
    mem,
};
use std::{num::NonZero, ptr};

unsafe fn write_node<'a, 'd, R: Copy>(
    root: &'a segments::raw::Ranged<'d>,
    index: linked::raw::Index,
    output: *mut Option<segments::raw::Data<'d, (), R>>,
    ranges: R,
) -> linked::raw::Vacant<segments::raw::Part<'d>, &'a linked::raw::Store<segments::raw::Part<'d>>> {
    let state = match unsafe { &mut *root.nodes.value_ptr(index) } {
        segments::raw::Part::Contiguous(owner) => segments::raw::State::Contiguous {
            owner: unsafe { ptr::read(owner) },
            inline: (),
        },
        segments::raw::Part::Ranges(owner, _) => segments::raw::State::Ranges {
            owner: unsafe { ptr::read(owner) },
            ranges,
        },
    };
    unsafe {
        ptr::write(output, Some(segments::raw::Data { state }));
        root.nodes.set_next(index, index);
        linked::raw::Vacant::detached(&root.nodes, index)
    }
}

pub(super) unsafe fn pop_plain<'d, R: Copy, const FIRST: bool, const N: usize>(
    held: *mut segments::raw::Held<segments::raw::Run<'d>>,
    output: *mut segments::raw::State<'d, (), R>,
    index: linked::raw::Index,
    offset: &mut usize,
    mut targets: [&mut Charge; N],
) -> (usize, usize) {
    let root = unsafe { &raw mut (*held).root };
    let input: &segments::raw::Plain<'d> = unsafe { &*root };
    let row = unsafe { &mut *input.rows.value_ptr(index) };
    let mut head = row.links.head_raw();
    let mut released = (0, 0);
    loop {
        let stored = unsafe { input.nodes.value(head) };
        let len = if FIRST { *offset } else { stored.len().get() };
        let Some(left) = offset.checked_sub(len) else {
            break;
        };
        *offset = left;
        let resident = buffer::Residency::resident(stored);
        let owner = unsafe { ptr::read(stored.as_inner().owner()) };
        if row.totals.nodes.get() == 2 {
            let tail = row.links.tail_raw();
            drop(unsafe { linked::raw::Live::detached(&input.rows, index) });
            drop(unsafe { linked::raw::Vacant::detached(&input.nodes, head) });
            let rest = unsafe { input.nodes.take::<_, true>(tail) };
            let original = unsafe { ptr::read(root) };
            let suffix = segments::raw::State::Contiguous {
                owner: rest,
                inline: (),
            };
            unsafe { ptr::write(output, suffix) };
            drop(original);
            head = linked::raw::Index::NONE;
        } else {
            let next = unsafe { input.nodes.next(head) };
            unsafe { row.remove_front(next, len, resident) };
            drop(unsafe { linked::raw::Vacant::detached(&input.nodes, head) });
            head = next;
        }
        drop(owner);
        if resident != 0 {
            for target in &mut targets {
                segments::raw::add_charge(target, len, resident, 1);
            }
        }
        released.0 += resident;
        released.1 += 1;
        if left == 0 || head == linked::raw::Index::NONE {
            break;
        }
    }
    released
}

unsafe fn retire_ranged<'d, R: Copy>(
    root: *mut mem::raw::Owner<segments::raw::Ranged<'d>>,
    output: *mut Option<segments::raw::Data<'d, (), R>>,
    row: Option<linked::raw::Index>,
    head: linked::raw::Index,
    len: usize,
    resident: usize,
    ranges: R,
) {
    let input: &segments::raw::Ranged<'d> = unsafe { &*root };
    match row {
        None => {
            let original = unsafe { ptr::read(root) };
            unsafe { ptr::write(output, None) };
            drop(unsafe { linked::raw::Vacant::detached(&input.nodes, head) });
            drop(original);
        }
        Some(index) => {
            let row = unsafe { &mut *input.rows.value_ptr(index) };
            let after = unsafe { input.nodes.next(head) };
            if row.totals.nodes.get() == 2 {
                drop(unsafe { linked::raw::Vacant::detached(&input.nodes, head) });
                drop(unsafe { linked::raw::Live::detached(&input.rows, index) });
                let original = unsafe { ptr::read(root) };
                drop(unsafe { write_node(input, after, output, ranges) });
                drop(original);
            } else {
                drop(unsafe { linked::raw::Vacant::detached(&input.nodes, head) });
                row.totals.logical =
                    unsafe { NonZero::new_unchecked(row.totals.logical.get() - 1) };
                unsafe { row.remove_front(after, len, resident) };
            }
        }
    }
}

pub(in crate::buffer::segments::raw) unsafe fn pop_ranged<'d, R: Copy, const N: usize>(
    held: &mut segments::raw::Held<segments::raw::Part<'d>, NonZero<u32>>,
    ranges: R,
    output: *mut Option<segments::raw::Data<'d, (), R>>,
    len: usize,
    targets: &mut [&mut Charge; N],
) -> usize {
    let segments::raw::Held { root, key } = held;
    let input = unsafe { &*ptr::from_ref(&**root) };
    let (head, row) = match key.decode() {
        segments::raw::Occupied::Single(index) => (index, None),
        segments::raw::Occupied::Multi(index) => {
            let head = unsafe { input.rows.value(index) }.links.head_raw();
            (head, Some(index))
        }
    };
    match unsafe { &mut *input.nodes.value_ptr(head) } {
        segments::raw::Part::Contiguous(owner) => {
            let resident = buffer::Residency::resident(owner);
            let _owner = unsafe { ptr::read(owner.as_inner().owner()) };
            unsafe { retire_ranged(root, output, row, head, len, resident, ranges) };
            resident
        }
        segments::raw::Part::Ranges(owner, _) => {
            // SAFETY: the caller admitted this nonempty first span of the chain.
            if unsafe { owner.pop_front(NonZero::new_unchecked(len)) }.is_continue() {
                let resident = if N == 0 {
                    0
                } else {
                    buffer::Residency::resident(owner)
                };
                match row {
                    None => {
                        let original = unsafe { ptr::read(root) };
                        drop(unsafe { write_node(input, head, output, ranges) });
                        drop(original);
                    }
                    Some(index) => {
                        let row = unsafe { &mut *input.rows.value_ptr(index) };
                        row.totals.logical =
                            unsafe { NonZero::new_unchecked(row.totals.logical.get() - 1) };
                        row.totals.len =
                            unsafe { NonZero::new_unchecked(row.totals.len.get() - len) };
                    }
                }
                if resident != 0 {
                    for target in targets {
                        segments::raw::add_charge(target, len, 0, 0);
                    }
                }
                return 0;
            }
            let resident = buffer::Residency::resident(owner);
            let _owner = unsafe { ptr::read(&owner.owner) };
            unsafe { retire_ranged(root, output, row, head, len, resident, ranges) };
            resident
        }
    }
}

pub(in crate::buffer::segments::raw) unsafe fn pop_first<'d, R: Copy>(
    held: &mut segments::raw::Held<segments::raw::Run<'d>>,
    state: *mut segments::raw::State<'d, (), R>,
    output: *mut Option<segments::raw::Data<'d, (), R>>,
    mut len: usize,
) -> usize {
    match held.key.decode() {
        segments::raw::Occupied::Single(index) => {
            let root = &mut held.root;
            let input: &segments::raw::Plain<'d> = root;
            let stored = unsafe { input.nodes.value(index) };
            let resident = buffer::Residency::resident(stored);
            let _owner = unsafe { ptr::read(stored.as_inner().owner()) };
            drop(unsafe { linked::raw::Vacant::detached(&input.nodes, index) });
            let _root = unsafe { ptr::read(root) };
            unsafe { ptr::write(output, None) };
            resident
        }
        segments::raw::Occupied::Multi(index) => unsafe {
            pop_plain::<R, true, 0>(held, state, index, &mut len, []).0
        },
    }
}
