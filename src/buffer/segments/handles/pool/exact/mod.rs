use crate::{
    buffer,
    buffer::{
        segments,
        segments::{Chain, Key, Pool, Totals, chain::edit::Part, handles},
        storage,
    },
    depot::arena::linked::{fifo::ends, slots},
};

/// Fresh, unaliased metadata capacity owned by one prepared build.
pub struct Exact<T, S> {
    handle: Pool<T>,
    source: S,
}

impl<T: buffer::raw::Segment, S: buffer::raw::Sequence<T>> Exact<T, S> {
    pub fn try_new(source: S) -> Result<Self, crate::alloc::Error> {
        let handle = Exact::try_with_totals(source.totals())?.handle;
        Ok(Self { handle, source })
    }

    pub fn try_collect(self) -> Result<segments::Many<T>, S::Error> {
        let mut owners = self.source.owners();
        let exact = Exact {
            handle: self.handle,
            source: self.source.totals(),
        };
        // SAFETY: the immutable sequence retains its admitted totals and yields the corresponding owners.
        unsafe { exact.try_collect_from(&mut owners) }
    }
}

impl<'a, T: buffer::raw::Segment> Exact<T, &'a Totals> {
    pub(in crate::buffer) fn try_with_totals(
        source: &'a Totals,
    ) -> Result<Self, crate::alloc::Error> {
        let parts = handles::Parts::try_new(segments::Plan {
            segments: source.count.get() as usize,
            chains: 1,
        })?;
        Ok(Self {
            handle: Pool::allocate(parts)?,
            source,
        })
    }

    /// # Safety
    /// Success yields the admitted count of at least two owners with these logical
    /// and resident lengths. Failure yields at most that count before its error.
    pub(in crate::buffer) unsafe fn try_collect_from<E>(
        self,
        owners: &mut impl Iterator<Item = Result<storage::NonEmpty<T>, E>>,
    ) -> Result<segments::Many<T>, E> {
        let nodes = handles::nodes(&self.handle);
        let output = nodes.pointer().as_ptr();
        let mut written = 0;
        let count = self.source.count.get();
        for value in owners {
            let value = match value {
                Ok(value) => value,
                Err(error) => {
                    // SAFETY: teardown drops exactly the owners written so far, in input order.
                    unsafe { nodes.publish_prefix::<false>(written) };
                    return Err(error);
                }
            };
            let next = written + 1;
            let after = if next == count {
                slots::Index::<()>::NONE.raw()
            } else {
                next
            };
            // SAFETY: each yielded owner has an admitted slot in this private pool.
            unsafe { slots::Node::write(output.add(written as usize), value, after) };
            written = next;
        }
        // SAFETY: terminal success completes every owner described by the source.
        let node = unsafe { self.handle.write_totals(*self.source) };
        Ok(unsafe { self.handle.finish::<true>(written, node) })
    }
}

impl<T: buffer::raw::Segment> Exact<T, ()> {
    #[inline(always)]
    pub(in crate::buffer::segments) fn try_reserve(
        current: segments::Count,
        growth: Totals,
    ) -> Result<Self, crate::alloc::Error> {
        let required = segments::Count::new(growth.count.get());
        let handle = Pool::allocate(handles::Parts::try_reserve(current, required)?)?;
        // SAFETY: only the totals field is initialized until both parts have moved.
        unsafe { handle.write_totals(growth) };
        Ok(Self { handle, source: () })
    }

    /// # Safety
    /// This reservation admitted the unchanged parts in this order. A borrowed multi
    /// edit is consumed and its owning Many must be replaced or retired.
    #[inline(always)]
    pub(in crate::buffer::segments) unsafe fn join<A: Part<T>, B: Part<T>>(
        self,
        first: A,
        second: B,
    ) -> segments::Many<T> {
        let nodes = handles::nodes(&self.handle);
        // SAFETY: both nonempty parts fit the private pool and own disjoint runs in input order.
        unsafe {
            let next = first.move_to::<false>(nodes, 0);
            let written = second.move_to::<true>(nodes, next);
            let node = handles::descriptors(&self.handle).pointer().as_ptr();
            self.handle.finish::<false>(written, node)
        }
    }
}

impl<T: buffer::raw::Segment> Pool<T> {
    /// # Safety
    /// Slot zero is the private, uninitialized descriptor of this admitted build.
    unsafe fn write_totals(&self, totals: Totals) -> *mut slots::Node<handles::Descriptor> {
        let node = handles::descriptors(self).pointer().as_ptr();
        let (desc, _) = unsafe { slots::Node::parts(node) };
        unsafe { (&raw mut (*desc).totals).write(totals) };
        node
    }

    /// # Safety
    /// `node` is this pool's private descriptor zero with totals for these completed
    /// nodes in order, at least two. FULL means every node slot was used.
    unsafe fn finish<const FULL: bool>(
        self,
        written: u32,
        node: *mut slots::Node<handles::Descriptor>,
    ) -> segments::Many<T> {
        let descs = handles::descriptors(&self);
        let first = slots::Index::new(0);
        let last = slots::Index::new(written - 1);
        unsafe {
            let (desc, next) = slots::Node::parts(node);
            (&raw mut (*desc).links).write(ends::Exclusive::from_ends(first, last));
            next.write(slots::Index::<()>::NONE.raw());
            descs.publish_prefix::<true>(1);
            handles::nodes(&self).publish_prefix::<FULL>(written);
        }
        let mut sequence = Chain::new(self);
        sequence.key = Key::multi(first);
        // SAFETY: the published descriptor owns the complete multi-node partition.
        unsafe { segments::Many::new(sequence) }
    }
}

const _: () = assert!(
    size_of::<Exact<storage::Shared, &segments::Many<storage::Shared>>>() == 2 * size_of::<usize>()
);
