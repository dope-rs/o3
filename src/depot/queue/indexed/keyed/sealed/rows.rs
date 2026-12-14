use crate::{
    alloc,
    base::marker::ThreadBound,
    depot::{
        self, capacity,
        queue::{
            indexed::keyed::{self, sealed::parts},
            links,
        },
    },
    mem::credit,
};
use std::{num::NonZero, ops::ControlFlow};

pub trait Schedule: parts::Closed + Sized {
    type Fields: Default;
    type Plan;

    fn try_new(plan: Self::Plan) -> Result<Self, alloc::Error>;

    fn cursor(&mut self) -> Option<&mut Option<links::Index>> {
        None
    }
}

pub struct Scan(Option<links::Index>);

impl parts::Closed for Scan {}

impl Schedule for Scan {
    type Fields = ();
    type Plan = ();

    fn try_new((): ()) -> Result<Self, alloc::Error> {
        Ok(Self(None))
    }

    fn cursor(&mut self) -> Option<&mut Option<links::Index>> {
        Some(&mut self.0)
    }
}

pub(super) struct Item<R, F> {
    pub(super) value: R,
    hook: links::Hook,
    pub(super) fields: F,
}

unsafe impl<R, F> depot::raw::Hooks for Vec<Item<R, F>> {
    unsafe fn hook_raw(&self, index: links::Index) -> &links::Hook {
        &unsafe { self.get_unchecked(index.get()) }.hook
    }
}

pub struct Rows<R, S: Schedule> {
    nodes: Vec<Item<R, S::Fields>>,
    queue: links::raw::Chain<u32>,
    schedule: S,
    _bound: ThreadBound,
}

pub struct Row<'a, R, S: Schedule, const LINKED: bool = true> {
    rows: &'a mut Rows<R, S>,
    index: links::Index,
}

impl<R, S: Schedule> Rows<R, S> {
    pub fn try_new(capacity: capacity::Count, plan: S::Plan) -> Result<Self, alloc::Error> {
        Ok(Self {
            nodes: alloc::Global.try_vec(capacity.get())?,
            queue: links::raw::Chain::new(),
            schedule: S::try_new(plan)?,
            _bound: ThreadBound::NEW,
        })
    }

    pub fn initialized(&self) -> u32 {
        self.nodes.len() as u32
    }

    pub fn active_count(&self) -> u32 {
        self.queue.len() as u32
    }

    pub fn push(&mut self, value: R) -> Result<links::Index, R> {
        let next = self.initialized();
        let Some(slot) = alloc::raw::Vacant::spare(&mut self.nodes) else {
            return Err(value);
        };
        let index = links::Index::from(NonZero::<u32>::MIN.saturating_add(next));
        slot.insert(Item {
            value,
            hook: links::Hook::new(index),
            fields: S::Fields::default(),
        });
        Ok(index)
    }

    pub fn get(&self, index: usize) -> Option<&R> {
        Some(&self.nodes.get(index)?.value)
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut R> {
        Some(&mut self.nodes.get_mut(index)?.value)
    }

    pub fn select(&mut self, index: links::Index) -> Option<Row<'_, R, S, false>> {
        self.nodes.get(index.get())?;
        Some(Row { rows: self, index })
    }

    pub fn set_active(&mut self, index: links::Index, active: bool) -> Option<bool> {
        Some(self.select(index)?.set_active(active).is_some())
    }

    unsafe fn remove(&mut self, index: links::Index) {
        let hook = &unsafe { self.nodes.get_unchecked(index.get()) }.hook;
        if let Some(cursor) = self.schedule.cursor()
            && *cursor == Some(index)
        {
            *cursor = hook.next_index();
        }
        unsafe { self.queue.unlink::<false>(&self.nodes, index, hook) };
    }

    pub fn front(&mut self) -> Option<Row<'_, R, S>> {
        let index = self.queue.first()?;
        Some(Row { rows: self, index })
    }
}

impl<R> Rows<R, Scan> {
    pub fn restart(&mut self) -> u32 {
        self.schedule.0 = None;
        self.active_count()
    }

    pub fn current(&mut self) -> Option<Row<'_, R, Scan>> {
        match self.schedule.0 {
            Some(index) => Some(Row { rows: self, index }),
            None => self.front(),
        }
    }
}

impl<R, S: Schedule, const LINKED: bool> Row<'_, R, S, LINKED> {
    pub fn index(&self) -> links::Index {
        self.index
    }

    fn item(&self) -> &Item<R, S::Fields> {
        unsafe { self.rows.nodes.get_unchecked(self.index.get()) }
    }

    pub fn get(&self) -> &R {
        &self.item().value
    }

    pub fn get_mut(&mut self) -> &mut R {
        &mut unsafe { self.rows.nodes.get_unchecked_mut(self.index.get()) }.value
    }
}

impl<R, S: Schedule> Row<'_, R, S, false> {
    pub fn set_active(self, active: bool) -> Option<u32> {
        let hook = &self.item().hook;
        let index = self.index;
        if index.is_linked(hook) == active {
            return None;
        }
        if active {
            unsafe { self.rows.queue.link_back(&self.rows.nodes, index, hook) };
        } else {
            unsafe { self.rows.remove(index) };
        }
        Some(self.rows.active_count())
    }
}

impl<R, S: Schedule> Row<'_, R, S> {
    pub fn remove(self) -> u32 {
        unsafe { self.rows.remove(self.index) };
        self.rows.active_count()
    }
}

impl<R> Row<'_, R, Scan> {
    pub fn advance(&mut self) -> ControlFlow<()> {
        let next = self.item().hook.next_index();
        self.rows.schedule.0 = next;
        match next {
            Some(_) => ControlFlow::Continue(()),
            None => ControlFlow::Break(()),
        }
    }
}

impl<R, T, F: keyed::Lane> Row<'_, R, keyed::Parts<T, F>> {
    pub fn move_to_back(self) {
        unsafe {
            self.rows
                .queue
                .rotate(&self.rows.nodes, self.index, &self.item().hook, true)
        };
    }
}

impl<R, T, F: keyed::Lane> Rows<R, keyed::Parts<T, F>> {
    pub fn view(&self, index: usize) -> Option<keyed::View<'_, R, T, F>> {
        Some(keyed::View {
            node: self.nodes.get(index)?,
            arena: &self.schedule.arena,
        })
    }

    pub fn write(&mut self, index: usize) -> Option<keyed::Write<'_, R, T, F>> {
        Some(keyed::Write {
            node: self.nodes.get_mut(index)?,
            arena: &self.schedule.arena,
        })
    }

    pub fn writes(&mut self) -> impl Iterator<Item = keyed::Write<'_, R, T, F>> {
        let arena = &self.schedule.arena;
        self.nodes
            .iter_mut()
            .map(move |node| keyed::Write { node, arena })
    }

    pub fn try_batch(
        &mut self,
        count: capacity::Count,
    ) -> Result<keyed::Batch<'_, R, T, F>, credit::Error> {
        let arena = &self.schedule.arena;
        Ok(parts::Batch {
            reserve: arena.try_reserve(count)?,
            arena,
            nodes: &mut self.nodes,
        })
    }
}
