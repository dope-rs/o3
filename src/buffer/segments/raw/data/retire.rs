use crate::{
    buffer::{self, hold::Charge, segments},
    depot::arena::linked,
    mem,
};
use std::{convert::Infallible, num::NonZero, ptr};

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

pub(in crate::buffer::segments::raw) unsafe fn pop_plain<'d, R: Copy>(
    root: *mut mem::raw::Owner<segments::raw::Plain<'d>>,
    output: *mut segments::raw::State<'d, (), R>,
    index: linked::raw::Index,
    len: usize,
) -> usize {
    let input = unsafe { (*root).get() };
    let row = unsafe { &mut *input.rows.value_ptr(index) };
    let head = row.links.head_raw();
    let stored = unsafe { input.nodes.value(head) };
    let resident = buffer::Residency::resident(stored);
    let _owner = unsafe { ptr::read(stored.as_inner().owner()) };
    if row.totals.nodes.get() == 2 {
        let tail = row.links.tail_raw();
        drop(unsafe { linked::raw::Live::detached(&input.rows, index) });
        drop(unsafe { linked::raw::Vacant::detached(&input.nodes, head) });
        let rest = unsafe { input.nodes.take::<_, true>(tail) };
        let original = unsafe { ptr::read(root) };
        unsafe {
            ptr::write(
                output,
                segments::raw::State::Contiguous {
                    owner: rest,
                    inline: (),
                },
            )
        };
        drop(original);
    } else {
        unsafe { row.remove_front(input.nodes.next(head), len, resident) };
        drop(unsafe { linked::raw::Vacant::detached(&input.nodes, head) });
    }
    resident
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
    let input = unsafe { (*root).get() };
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
    root: &mut mem::raw::Owner<segments::raw::Ranged<'d>>,
    key: &mut segments::raw::Key,
    ranges: R,
    output: *mut Option<segments::raw::Data<'d, (), R>>,
    len: usize,
    targets: &mut [&mut Charge; N],
) -> usize {
    let input = unsafe { &*ptr::from_ref(root.get()) };
    let (head, row) = match unsafe { key.occupied() } {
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
            if owner.pop_front().is_continue() {
                let resident = if N == 0 { 0 } else { owner.resident() };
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
            let resident = owner.resident();
            let _owner = unsafe { ptr::read(&owner.owner) };
            unsafe { retire_ranged(root, output, row, head, len, resident, ranges) };
            resident
        }
    }
}

pub(in crate::buffer::segments::raw) unsafe fn pop_first<'d, R: Copy>(
    root: &mut mem::raw::Owner<segments::raw::Plain<'d>>,
    key: &segments::raw::Key,
    state: *mut segments::raw::State<'d, (), R>,
    output: *mut Option<segments::raw::Data<'d, (), R>>,
    len: usize,
) -> usize {
    match unsafe { key.occupied() } {
        segments::raw::Occupied::Single(index) => {
            let input = root.get();
            let stored = unsafe { input.nodes.value(index) };
            let resident = buffer::Residency::resident(stored);
            let _owner = unsafe { ptr::read(stored.as_inner().owner()) };
            drop(unsafe { linked::raw::Vacant::detached(&input.nodes, index) });
            let _root = unsafe { ptr::read(root) };
            unsafe { ptr::write(output, None) };
            resident
        }
        segments::raw::Occupied::Multi(index) => unsafe {
            pop_plain(ptr::from_mut(root), state, index, len)
        },
    }
}

pub(in crate::buffer::segments::raw) unsafe fn pop_before<'d>(
    source: &mut segments::raw::State<'d, (), Infallible>,
    offset: &mut usize,
) -> Option<(usize, usize)> {
    let output = ptr::from_mut(&mut *source);
    match source {
        segments::raw::State::Contiguous { .. } => return None,
        segments::raw::State::Plain { root, key } => match unsafe { key.occupied() } {
            segments::raw::Occupied::Single(_) => return None,
            segments::raw::Occupied::Multi(index) => {
                let input = root.get();
                let row = unsafe { input.rows.value(index) };
                let head = row.links.head_raw();
                let len = unsafe { input.nodes.value(head) }.len().get();
                if len > *offset {
                    return None;
                }
                *offset -= len;
                let resident = unsafe { pop_plain(ptr::from_mut(root), output, index, len) };
                Some((len, resident))
            }
        },
        segments::raw::State::Ranges { ranges, .. }
        | segments::raw::State::Ranged { ranges, .. } => match *ranges {},
    }
}
