use std::{convert::Infallible, mem::MaybeUninit, num::NonZero};

use crate::{
    alloc::{self, VecExt as _},
    depot::map::{
        Plan,
        keyed::pool::{
            Allot, Gone, Handled, Listed, Live, Lodging, Planned, Pool, Room, Sight, Steady,
        },
    },
};

const FREE: u32 = 1 << 31;

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Grip<const MAX: u32>(NonZero<u64>);

struct Slot<T> {
    stamp: u32,
    next: u32,
    value: MaybeUninit<T>,
}

pub struct Chain<T, const MAX: u32> {
    rows: Vec<Slot<T>>,
    free: u32,
    spare: u32,
}

impl<const MAX: u32> Grip<MAX> {
    pub const fn from_raw(raw: NonZero<u64>) -> Option<Self> {
        if raw.get() as u32 != 0 && (raw.get() >> 32) as u32 <= MAX {
            Some(Self(raw))
        } else {
            None
        }
    }

    pub const fn raw(self) -> NonZero<u64> {
        self.0
    }
}

impl<T, const MAX: u32> Chain<T, MAX> {
    pub const fn spare(&self) -> usize {
        self.spare as usize
    }

    fn row(&self, slot: &Live<Self>) -> &Slot<T> {
        unsafe { self.rows.get_unchecked(slot.slot().get() as usize - 1) }
    }

    fn row_mut(&mut self, slot: &Live<Self>) -> &mut Slot<T> {
        unsafe { self.rows.get_unchecked_mut(slot.slot().get() as usize - 1) }
    }

    fn free(&mut self, slot: Live<Self>) {
        let head = self.free;
        let row = self.row_mut(&slot);
        if row.stamp < MAX {
            row.stamp = (row.stamp + 1) | FREE;
            row.next = head;
            self.free = slot.slot().get();
            self.spare += 1;
        } else {
            row.stamp = FREE | MAX;
        }
    }
}

impl<T, const MAX: u32> Planned for Chain<T, MAX> {
    fn try_new(plan: Plan) -> Result<Self, alloc::Error> {
        const { assert!(MAX < FREE) };
        Ok(Self {
            rows: Vec::try_new(plan.capacity().get())?,
            free: 0,
            spare: plan.capacity().raw(),
        })
    }
}

impl<T, const MAX: u32> Pool for Chain<T, MAX> {
    type Record = T;
    type Mark = Infallible;

    fn limit(&self) -> usize {
        self.rows.capacity()
    }

    fn fill(&mut self, room: Room<Self>, record: T) {
        self.spare -= 1;
        if self.free == room.slot().get() {
            let row = self.row_mut(&Live::new(room.slot()));
            let next = row.next;
            row.stamp &= !FREE;
            row.value.write(record);
            self.free = next;
        } else {
            unsafe { alloc::raw::Vacant::new(&mut self.rows) }.insert(Slot {
                stamp: 0,
                next: 0,
                value: MaybeUninit::new(record),
            });
        }
    }

    fn live(&self, slot: Live<Self>) -> &T {
        unsafe { self.row(&slot).value.assume_init_ref() }
    }

    fn live_mut(&mut self, slot: Live<Self>) -> &mut T {
        unsafe { self.row_mut(&slot).value.assume_init_mut() }
    }

    fn take(&mut self, slot: Live<Self>) -> Gone<Self> {
        let record = unsafe { self.row(&slot).value.assume_init_read() };
        self.free(slot);
        Gone {
            record,
            moved: None,
        }
    }

    fn shed(&mut self, slot: Live<Self>) -> Option<NonZero<u32>> {
        unsafe { self.row_mut(&slot).value.assume_init_drop() };
        self.free(slot);
        None
    }

    fn seen(&self, slot: NonZero<u32>) -> Lodging {
        match self.rows.get(slot.get() as usize - 1) {
            Some(row) if row.stamp & FREE == 0 => Lodging::Listed,
            Some(_) | None => Lodging::Absent,
        }
    }
}

impl<T, const MAX: u32> Steady for Chain<T, MAX> {}

impl<T, const MAX: u32> Allot for Chain<T, MAX> {
    fn room(&self) -> Option<NonZero<u32>> {
        if self.spare == 0 {
            return None;
        }
        match NonZero::new(self.free) {
            Some(slot) => Some(slot),
            None => NonZero::new(self.rows.len() as u32 + 1),
        }
    }
}

impl<T, const MAX: u32> Handled for Chain<T, MAX> {
    type Handle = Grip<MAX>;

    fn slot(key: Grip<MAX>) -> Option<NonZero<u32>> {
        NonZero::new(key.0.get() as u32)
    }

    fn key(&self, slot: Live<Self>) -> Grip<MAX> {
        let stamp = self.row(&slot).stamp;
        Grip(NonZero::<u64>::from(slot.slot()) | (u64::from(stamp) << 32))
    }

    fn exact(&self, key: Grip<MAX>) -> Option<Listed<Self>> {
        let slot = <Self as Handled>::slot(key)?;
        let row = self.rows.get(slot.get() as usize - 1)?;
        if row.stamp == (key.0.get() >> 32) as u32 {
            Some(Listed::new(slot))
        } else {
            None
        }
    }

    fn found(&self, key: Grip<MAX>) -> Option<Sight<Self>> {
        Some(Sight {
            live: self.exact(key)?.live(),
            mark: None,
        })
    }
}

impl<T, const MAX: u32> Drop for Chain<T, MAX> {
    fn drop(&mut self) {
        for row in &mut self.rows {
            if row.stamp & FREE == 0 {
                unsafe { row.value.assume_init_drop() };
            }
        }
    }
}

const _: () = {
    assert!(size_of::<Slot<[u64; 3]>>() == 32);
    assert!(size_of::<Option<Grip<{ u32::MAX >> 1 }>>>() == 8);
    assert!(size_of::<Sight<Chain<u64, 1>>>() == 4);
};
