use crate::depot::queue::indexed::fifo;

pub struct Archive<C, M> {
    owner: C,
    marks: M,
}

impl<C, M> Archive<C, M> {
    pub fn new<'s, H: 's, D: 's, P>(owner: C) -> Self
    where
        C: fifo::raw::Source<'s, H, D, P>,
        M: fifo::raw::Layout,
    {
        let marks = M::initial(fifo::raw::Mark(owner.chain().head()));
        Self { owner, marks }
    }

    pub fn cursor<'s, H, D, P>(&self) -> fifo::raw::Cursor<'_, 's, H, D, P>
    where
        C: fifo::raw::Source<'s, H, D, P>,
    {
        self.owner.chain().cursor()
    }

    pub fn payload<'a, 's: 'a, H: 's, D: 's, P>(&'a self) -> &'a P
    where
        C: fifo::raw::Source<'s, H, D, P>,
    {
        self.owner.chain().payload()
    }

    pub fn section<'s, H, D, P>(&self) -> fifo::raw::Section<'_, 's, H, D, P, M>
    where
        C: fifo::raw::Source<'s, H, D, P>,
    {
        self.owner.chain().section(&self.marks)
    }

    pub fn owner(&self) -> &C {
        &self.owner
    }

    pub fn into_chain(self) -> C {
        self.owner
    }
}
