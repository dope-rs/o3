use crate::{
    alloc,
    depot::{
        self, Bounds,
        queue::{pool, ring},
    },
};

pub struct Duplex<T, U, S, I> {
    outbound: pool::Lanes<T, S>,
    ready: pool::Lanes<U>,
    incoming: ring::Fifo<(usize, I)>,
}

#[derive(Debug)]
pub enum DuplexError {
    Outbound(alloc::Error),
    Ready(alloc::Error),
    Incoming(alloc::Error),
}

pub struct Inbox<'a, I> {
    incoming: &'a mut ring::Fifo<(usize, I)>,
    index: usize,
}

pub struct Arrival<'a, S, I> {
    front: ring::raw::Front<'a, (usize, I)>,
    state: &'a mut S,
}

pub struct Candidate<'a, T, S, I> {
    front: ring::raw::Front<'a, (usize, I)>,
    lanes: &'a mut pool::Lanes<T, S>,
    left: usize,
}

type Joined<'a, T, U, S, I> = (pool::Lane<'a, T, S>, pool::Lane<'a, U>, Inbox<'a, I>);

impl<T, U, S, I> Duplex<T, U, S, I> {
    pub fn try_new(plan: pool::Plan) -> Result<Self, DuplexError>
    where
        S: alloc::Blank,
    {
        Ok(Self {
            outbound: pool::Lanes::try_new(plan).map_err(DuplexError::Outbound)?,
            ready: pool::Lanes::try_new(plan).map_err(DuplexError::Ready)?,
            incoming: ring::Fifo::try_new(plan.slots).map_err(DuplexError::Incoming)?,
        })
    }

    pub fn try_bind_mut(&mut self, index: usize) -> Result<Joined<'_, T, U, S, I>, Bounds> {
        let lane = self.outbound.try_bind_mut(index)?;
        let ready = depot::raw::Project::project(unsafe {
            depot::raw::Proof::initialized((&mut self.ready, index))
        });
        let inbox = Inbox {
            incoming: &mut self.incoming,
            index,
        };
        Ok((lane, ready, inbox))
    }

    pub fn available(&self) -> usize {
        self.outbound.available()
    }

    pub fn views(&self) -> impl ExactSizeIterator<Item = pool::View<'_, T, S>> {
        (0..self.outbound.len()).map(|index| {
            depot::raw::Project::project(unsafe {
                depot::raw::Proof::initialized((&self.outbound, index))
            })
        })
    }

    pub fn has_incoming(&self) -> bool {
        !self.incoming.is_empty()
    }

    pub fn discard(&mut self) {
        self.incoming.clear();
    }

    pub fn front(&mut self) -> Option<Candidate<'_, T, S, I>> {
        let len = self.incoming.len();
        Some(Candidate {
            front: self.incoming.front_entry()?,
            lanes: &mut self.outbound,
            left: len - 1,
        })
    }
}

impl<'a, T, S, I> Candidate<'a, T, S, I> {
    pub fn get(&self) -> (usize, &I, &S) {
        let &(index, ref item) = self.front.get();
        let lane = depot::raw::Project::project(unsafe {
            depot::raw::Proof::initialized((&*self.lanes, index))
        });
        (index, item, lane.state())
    }

    pub fn skip(self) -> Option<Self> {
        let front = self.front.rotate();
        Some(Self {
            front,
            lanes: self.lanes,
            left: self.left.checked_sub(1)?,
        })
    }

    pub fn retain(self) -> Arrival<'a, S, I> {
        let lane = depot::raw::Project::project(unsafe {
            depot::raw::Proof::initialized((self.lanes, self.front.get().0))
        });
        Arrival {
            front: self.front,
            state: lane.into_state(),
        }
    }
}

impl<I> Inbox<'_, I> {
    pub fn try_push(&mut self, item: I) -> Result<(), ring::Full>
    where
        I: Copy,
    {
        self.incoming.try_vacant()?.push_back((self.index, item));
        Ok(())
    }

    pub fn capacity(&self) -> usize {
        self.incoming.capacity()
    }

    pub fn clear(&mut self) {
        let mut scan = ring::raw::Scan::new(self.incoming);
        while let Some(mut front) = scan.front() {
            if front.get_mut().0 == self.index {
                drop(front.detach());
            } else {
                front.keep();
            }
        }
    }
}

impl<'a, S, I> Arrival<'a, S, I> {
    pub fn index(&self) -> usize {
        self.front.get().0
    }

    pub fn get(&self) -> &I {
        &self.front.get().1
    }

    pub fn remove(self) -> (I, &'a mut S) {
        (self.front.remove().1, self.state)
    }
}
