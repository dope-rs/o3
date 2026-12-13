use crate::depot::queue::indexed::fifo;

pub struct Section<'a, 's, H, D, P, M> {
    pub(super) chain: &'a fifo::raw::Chain<'s, H, D, P>,
    pub(super) marks: &'a M,
}

impl<H, D, P, M> Clone for Section<'_, '_, H, D, P, M> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<H, D, P, M> Copy for Section<'_, '_, H, D, P, M> {}

type Sections<'a, 's, H, D, P, A, B> = (Section<'a, 's, H, D, P, A>, Section<'a, 's, H, D, P, B>);

impl<'a, 's, H, D, P, A, B> Section<'a, 's, H, D, P, (A, B)> {
    pub fn split(self) -> Sections<'a, 's, H, D, P, A, B> {
        (
            self.chain.section(&self.marks.0),
            self.chain.section(&self.marks.1),
        )
    }
}

impl<'a, 's, H, D, P, const N: usize> Section<'a, 's, H, D, P, fifo::raw::Marks<N>> {
    pub fn resume<const I: usize>(self) -> fifo::raw::Cursor<'a, 's, H, D, P> {
        const { assert!(I < N) };
        fifo::raw::Cursor {
            owner: self.chain,
            next: self.marks.0[I].get().0,
            state: (),
        }
    }

    pub fn at<const I: usize>(
        self,
    ) -> fifo::raw::Walk<'a, fifo::raw::Marks<N>, fifo::raw::Cursor<'a, 's, H, D, P>> {
        fifo::raw::Walk {
            cursor: self.resume::<I>(),
            marks: self.marks,
        }
    }
}

impl<'a, 's, H, D, P, M> Section<'a, 's, H, D, P, M> {
    pub fn walk<S>(
        self,
        state: S,
    ) -> fifo::raw::Walk<'a, M, fifo::raw::Cursor<'a, 's, H, D, P, S>> {
        fifo::raw::Walk {
            cursor: self.chain.cursor().with_state(state),
            marks: self.marks,
        }
    }
}
