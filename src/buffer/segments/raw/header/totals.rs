use crate::{
    buffer::{
        self,
        segments::{
            self, Count,
            assembly::{self, total},
            ranges,
        },
    },
    depot::arena::linked::{self, fifo::ends},
};
use std::num::NonZero;

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(in crate::buffer::segments::raw) struct Totals<L = ()> {
    pub(in crate::buffer::segments::raw) nodes: NonZero<u32>,
    pub(in crate::buffer::segments::raw) logical: L,
    pub(in crate::buffer::segments::raw) len: NonZero<usize>,
    pub(in crate::buffer::segments::raw) resident: usize,
}

pub(in crate::buffer::segments::raw) trait Measure: buffer::Residency {
    fn extent(&self) -> (NonZero<usize>, NonZero<u32>);

    fn nodes(&self) -> NonZero<u32> {
        NonZero::<u32>::MIN
    }
}

pub(in crate::buffer::segments::raw) trait Total {
    fn of(source: &impl Measure) -> Self;
}

impl Total for NonZero<usize> {
    fn of(source: &impl Measure) -> Self {
        source.extent().0
    }
}

impl Total for NonZero<u32> {
    fn of(source: &impl Measure) -> Self {
        source.extent().1
    }
}

impl Total for usize {
    fn of(source: &impl Measure) -> Self {
        source.resident()
    }
}

impl Total for (NonZero<u32>, NonZero<u32>) {
    fn of(source: &impl Measure) -> Self {
        (source.extent().1, source.nodes())
    }
}

impl Total for (usize, NonZero<u32>, NonZero<u32>) {
    fn of(source: &impl Measure) -> Self {
        (source.resident(), source.extent().1, source.nodes())
    }
}

impl Total for Totals<NonZero<u32>> {
    fn of(source: &impl Measure) -> Self {
        let (len, logical) = source.extent();
        Self {
            nodes: source.nodes(),
            logical,
            len,
            resident: source.resident(),
        }
    }
}

impl<L> buffer::Residency for Totals<L> {
    fn resident(&self) -> usize {
        self.resident
    }
}

impl Measure for Totals<NonZero<u32>> {
    fn extent(&self) -> (NonZero<usize>, NonZero<u32>) {
        (self.len, self.logical)
    }

    fn nodes(&self) -> NonZero<u32> {
        self.nodes
    }
}

impl Measure for Totals {
    fn extent(&self) -> (NonZero<usize>, NonZero<u32>) {
        (self.len, self.nodes)
    }

    fn nodes(&self) -> NonZero<u32> {
        self.nodes
    }
}

impl Measure for segments::raw::Run<'_> {
    fn extent(&self) -> (NonZero<usize>, NonZero<u32>) {
        (self.len(), NonZero::<u32>::MIN)
    }
}

impl Measure for ranges::raw::Owned<'_> {
    fn extent(&self) -> (NonZero<usize>, NonZero<u32>) {
        (self.len, self.count())
    }
}

impl<M: Measure> From<&M> for Totals<NonZero<u32>> {
    fn from(source: &M) -> Self {
        Total::of(source)
    }
}

pub(in crate::buffer::segments::raw) trait Logical: Copy {
    fn counts(
        left: &Totals<Self>,
        right: &Totals<Self>,
    ) -> Result<(NonZero<u32>, Self), total::Error>;

    unsafe fn remaining(self, removed: NonZero<u32>) -> Self;
}
impl Logical for () {
    fn counts(
        left: &Totals<Self>,
        right: &Totals<Self>,
    ) -> Result<(NonZero<u32>, Self), total::Error> {
        Ok((checked_count(left.nodes, right.nodes)?, ()))
    }

    unsafe fn remaining(self, _: NonZero<u32>) -> Self {
        self
    }
}
impl Logical for NonZero<u32> {
    fn counts(
        left: &Totals<Self>,
        right: &Totals<Self>,
    ) -> Result<(NonZero<u32>, Self), total::Error> {
        let logical = checked_count(left.logical, right.logical)?;
        // SAFETY: each node contributes at least one of the admitted logical spans.
        let nodes = unsafe { NonZero::new_unchecked(left.nodes.get() + right.nodes.get()) };
        Ok((nodes, logical))
    }

    unsafe fn remaining(self, removed: Self) -> Self {
        // SAFETY: at least one logical span remains in the partition.
        unsafe { NonZero::new_unchecked(self.get() - removed.get()) }
    }
}
impl From<Totals<()>> for Totals<NonZero<u32>> {
    fn from(totals: Totals<()>) -> Self {
        Self {
            nodes: totals.nodes,
            logical: totals.nodes,
            len: totals.len,
            resident: totals.resident,
        }
    }
}

#[derive(Debug)]
pub(in crate::buffer::segments::raw) struct Descriptor<L = ()> {
    pub(in crate::buffer::segments::raw) links: ends::Exclusive<linked::raw::Index>,
    pub(in crate::buffer::segments::raw) totals: Totals<L>,
}

impl<L> Descriptor<L> {
    /// # Safety
    /// next is this original partition's first rest node, followed by a
    /// live tail. len and resident are the removed head's admitted totals.
    pub(in crate::buffer::segments::raw) unsafe fn remove_front(
        &mut self,
        next: linked::raw::Index,
        len: usize,
        resident: usize,
    ) {
        // SAFETY: this detached head has a live successor in the same partition.
        self.totals.nodes = unsafe { NonZero::new_unchecked(self.totals.nodes.get() - 1) };
        self.totals.len = unsafe { NonZero::new_unchecked(self.totals.len.get() - len) };
        self.totals.resident -= resident;
        self.links = unsafe { ends::Exclusive::from_ends(next, self.links.tail_raw()) };
    }
}

fn checked_count(first: NonZero<u32>, second: NonZero<u32>) -> Result<NonZero<u32>, total::Error> {
    first
        .checked_add(second.get())
        .ok_or(total::Error::Count(assembly::Overflow {
            current: Count::new(first.get()),
            added: Count::new(second.get()),
        }))
}

impl<L: Logical> Totals<L> {
    pub(in crate::buffer::segments::raw) fn try_join(
        self,
        added: Self,
    ) -> Result<Self, total::Error> {
        let (nodes, logical) = L::counts(&self, &added)?;
        let len = self
            .len
            .checked_add(added.len.get())
            .ok_or(total::Error::Logical(assembly::Overflow {
                current: self.len.get(),
                added: added.len.get(),
            }))?;
        let resident = total::Error::resident(self.resident, added.resident)?;
        Ok(Self {
            nodes,
            logical,
            len,
            resident,
        })
    }
}

impl From<&segments::raw::Run<'_>> for Totals<()> {
    fn from(owner: &segments::raw::Run<'_>) -> Self {
        Self {
            nodes: NonZero::<u32>::MIN,
            logical: (),
            len: owner.len(),
            resident: buffer::Residency::resident(owner),
        }
    }
}
