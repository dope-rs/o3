use std::num;

use o3::{
    depot,
    depot::{
        arena::linked::{head, slots},
        capacity,
    },
};

pub enum Operation<T> {
    Push(T),
    Pop,
}

pub struct Script<'a, 'b, T, const N: usize> {
    nodes: &'a depot::raw::Arena<T>,
    head: &'b mut head::List<()>,
    steps: [Operation<T>; N],
    peak: capacity::Count,
}

impl<'a, 'b, T, const N: usize> Script<'a, 'b, T, N> {
    pub fn head(&self) -> &head::List<()> {
        self.head
    }

    /// # Safety
    /// The topology and every retained node must belong to this exact pool.
    pub unsafe fn try_new(
        nodes: &'a depot::raw::Arena<T>,
        head: &'b mut head::List<()>,
        steps: [Operation<T>; N],
    ) -> Result<Self, Error> {
        let original = unsafe { nodes.iter(head) }.count();
        let mut current = original;
        let mut peak = original;
        for (index, step) in steps.iter().enumerate() {
            match step {
                Operation::Push(_) => current = current.checked_add(1).ok_or(Error::Overflow)?,
                Operation::Pop => {
                    current = current.checked_sub(1).ok_or(Error::Empty { index })?;
                }
            }
            peak = peak.max(current);
        }
        let peak = capacity::Count::new(u32::try_from(peak - original).map_err(Error::Capacity)?);
        Ok(Self {
            nodes,
            head,
            steps,
            peak,
        })
    }

    pub fn try_apply(self) -> Result<Result<(), Error>, (Self, capacity::Shortage)> {
        let mut reserve = match self.nodes.try_reserve(self.peak) {
            Ok(reserve) => reserve,
            Err(error) => return Err((self, error)),
        };
        for (index, step) in self.steps.into_iter().enumerate() {
            match step {
                Operation::Push(value) => unsafe {
                    let mut cursor = self.nodes.cursor(self.head);
                    let claim = slots::Reserve::claim(depot::raw::Proof::new(&mut reserve), value);
                    slots::Cursor::insert(depot::raw::Proof::new((&mut cursor, claim)));
                },
                Operation::Pop => {
                    let Some(entry) = (unsafe { self.nodes.front_entry(self.head) }) else {
                        return Ok(Err(Error::Empty { index }));
                    };
                    let (_, slot) = entry.take();
                    slots::Reserve::recycle(unsafe {
                        depot::raw::Proof::new((&mut reserve, slot))
                    });
                }
            }
        }
        Ok(Ok(()))
    }
}

#[derive(Debug)]
pub enum Error {
    Empty { index: usize },
    Overflow,
    Capacity(num::TryFromIntError),
}
