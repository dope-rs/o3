pub struct Queue<T, const N: usize> {
    slots: [Option<T>; N],
    head: u32,
    tail: u32,
}

#[must_use]
pub struct Room<'a, T, const N: usize>(&'a mut Queue<T, N>);

impl<'a, T, const N: usize> Room<'a, T, N> {
    pub fn back(&mut self) -> Option<&mut T> {
        self.0.back_mut()
    }

    pub fn push(self, item: T) -> &'a mut T {
        let Queue { slots, tail, .. } = self.0;
        let slot = &mut slots[*tail as usize % N];
        *tail = tail.wrapping_add(1);
        slot.insert(item)
    }
}

impl<T, const N: usize> Queue<T, N> {
    pub const BLANK: Self = {
        assert!(N.is_power_of_two() && N <= 1 << 31);
        Self {
            slots: [const { None }; N],
            head: 0,
            tail: 0,
        }
    };

    pub const fn len(&self) -> usize {
        self.tail.wrapping_sub(self.head) as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.tail == self.head
    }

    fn slot(&self, at: u32) -> &Option<T> {
        &self.slots[at as usize % N]
    }

    fn slot_mut(&mut self, at: u32) -> &mut Option<T> {
        &mut self.slots[at as usize % N]
    }

    pub fn back(&self) -> Option<&T> {
        self.slot(self.tail.wrapping_sub(1)).as_ref()
    }

    pub fn back_mut(&mut self) -> Option<&mut T> {
        self.slot_mut(self.tail.wrapping_sub(1)).as_mut()
    }

    pub fn get(&self, index: usize) -> Option<&T> {
        if index >= N {
            return None;
        }
        self.slot(self.head.wrapping_add(index as u32)).as_ref()
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        if index >= N {
            return None;
        }
        self.slot_mut(self.head.wrapping_add(index as u32)).as_mut()
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        (0..self.len() as u32).filter_map(|at| self.slot(self.head.wrapping_add(at)).as_ref())
    }

    pub fn room(&mut self) -> Option<Room<'_, T, N>> {
        self.slot(self.tail).is_none().then_some(Room(self))
    }

    pub fn pop_front(&mut self) -> Option<T> {
        let item = self.slot_mut(self.head).take()?;
        self.head = self.head.wrapping_add(1);
        Some(item)
    }
}

const _: () = {
    use std::num::NonZeroU8;

    assert!(size_of::<Queue<NonZeroU8, 32>>() == 40);
    assert!(size_of::<Room<'_, u64, 2>>() == 8);
};
