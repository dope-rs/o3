use crate::depot::arena::linked;
use std::{iter, ptr};

pub struct Iter<'a, 'd, I: Copy = (), R: Copy = ()> {
    source: &'a super::Data<'d, I, R>,
    node: *const (),
    range: u32,
}

impl<'a, 'd, I: Copy, R: Copy> Iter<'a, 'd, I, R> {
    fn first_range(part: &super::Part<'_>) -> u32 {
        match part {
            super::Part::Contiguous(_) => 0,
            super::Part::Ranges(owner, _) => owner.first,
        }
    }

    fn next_node(&mut self, node: &'a linked::raw::Node<super::Part<'d>>) {
        self.node = match &self.source.state {
            super::State::Ranged { root, .. } => match node.next::<()>().get() {
                Some(index) => ptr::from_ref(unsafe { root.get().nodes.slot(index) }).cast(),
                None => ptr::null(),
            },
            _ => ptr::null(),
        };
        if let Some(node) = unsafe {
            self.node
                .cast::<linked::raw::Node<super::Part<'d>>>()
                .as_ref()
        } {
            self.range = Self::first_range(unsafe { &*node.value_ptr() });
        }
    }
}

impl<'a, 'd, I: Copy, R: Copy> Iterator for Iter<'a, 'd, I, R> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        if let super::State::Plain { root, .. } = &self.source.state {
            let node = unsafe {
                self.node
                    .cast::<linked::raw::Node<super::Run<'d>>>()
                    .as_ref()
            }?;
            let owner: &'a super::Run<'d> = unsafe { &*node.value_ptr() };
            self.node = match node.next::<()>().get() {
                Some(index) => ptr::from_ref(unsafe { root.get().nodes.slot(index) }).cast(),
                None => ptr::null(),
            };
            return Some(owner.as_ref());
        }
        loop {
            if let Some(node) = unsafe {
                self.node
                    .cast::<linked::raw::Node<super::Part<'d>>>()
                    .as_ref()
            } {
                let part: &'a super::Part<'d> = unsafe { &*node.value_ptr() };
                match part {
                    super::Part::Contiguous(owner) => {
                        self.next_node(node);
                        return Some(owner.as_ref());
                    }
                    super::Part::Ranges(owner, _) => {
                        if let Some(bytes) = unsafe { owner.next::<false>(&mut self.range) } {
                            return Some(bytes);
                        }
                        self.next_node(node);
                    }
                }
            } else {
                return match &self.source.state {
                    super::State::Plain { .. } | super::State::Ranged { .. } => None,
                    super::State::Contiguous { owner, .. } if self.range == 0 => {
                        self.range = 1;
                        Some(owner.as_ref())
                    }
                    super::State::Contiguous { .. } => None,
                    super::State::Ranges { owner, .. } => unsafe {
                        owner.next::<false>(&mut self.range)
                    },
                };
            }
        }
    }
}

impl<I: Copy, R: Copy> iter::FusedIterator for Iter<'_, '_, I, R> {}

impl<'a, 'd, I: Copy, R: Copy> From<&'a super::Data<'d, I, R>> for Iter<'a, 'd, I, R> {
    fn from(source: &'a super::Data<'d, I, R>) -> Self {
        let (node, range) = match &source.state {
            super::State::Contiguous { .. } => (ptr::null(), 0),
            super::State::Ranges { owner, .. } => (ptr::null(), owner.first),
            super::State::Plain { root, key } => {
                let index = unsafe { key.occupied().head(root.get()) };
                (
                    ptr::from_ref(unsafe { root.get().nodes.slot(index.raw()) }).cast(),
                    0,
                )
            }
            super::State::Ranged { root, key, .. } => {
                let index = unsafe { key.occupied().head(root.get()) };
                let node = unsafe { root.get().nodes.slot(index.raw()) };
                let range = Iter::<I, R>::first_range(unsafe { &*node.value_ptr() });
                (ptr::from_ref(node).cast(), range)
            }
        };
        Iter {
            source,
            node,
            range,
        }
    }
}
