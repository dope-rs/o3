use std::{marker::PhantomData, ops::ControlFlow};

use crate::{
    alloc::{self, plane},
    depot::{
        self,
        queue::{links, tagged},
    },
};

type Shape<T> = alloc::raw::Columns<Node<T>, links::raw::Chain, (), (), u32, u32>;
type Store<T> = alloc::raw::Block<Shape<T>, (), (), Node<T>>;

struct Node<T> {
    value: T,
    hook: tagged::raw::Hook,
}

unsafe impl<T> depot::raw::TagStore for Store<T> {
    type Head = links::raw::Chain;
    type Heads = [links::raw::Chain];

    fn heads(&self) -> &Self::Heads {
        self.tail()
    }

    unsafe fn hook(&self, index: links::Index) -> &tagged::raw::Hook {
        &unsafe { self.as_ref().get_unchecked(index.get()) }.hook
    }
}

#[repr(transparent)]
pub struct Rows<'d, P, T, H = ()> {
    store: Store<T>,
    brand: links::raw::Brand<'d, (P, H)>,
}

impl<'d, P, T, H> Rows<'d, P, T, H> {
    pub fn try_new<S: Copy>(plan: links::raw::Plan<'d, P, H>, seed: S) -> Result<Self, alloc::Error>
    where
        T: From<S>,
    {
        let shape = Shape::try_split(plan.capacity.get(), plan.heads.get())?;
        let mut fill = alloc::raw::Uninit::try_new(shape)?.fill::<plane::Root>();
        let roots = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    let index = links::Index::ordinal(vacant.index());
                    vacant.insert(Node {
                        value: T::from(seed),
                        hook: tagged::raw::Hook::new(index),
                    })
                }
                ControlFlow::Break(roots) => break roots,
            };
        };
        Ok(Self {
            store: roots.fill::<plane::Tail>().blank().finish(()),
            brand: PhantomData,
        })
    }

    pub fn select(&self, index: usize) -> Option<(links::raw::Key<'d, P>, &T)> {
        let index = links::Index::within(index, self.store.as_ref().len() as u32)?;
        let key = links::raw::Key(index, PhantomData);
        Some((key, self.get(key)))
    }

    fn node(&self, key: links::raw::Key<'d, P>) -> &Node<T> {
        unsafe { self.store.as_ref().get_unchecked(key.index().get()) }
    }

    pub fn get(&self, key: links::raw::Key<'d, P>) -> &T {
        &self.node(key).value
    }

    fn chain(&self, head: &links::raw::Head<H>) -> &links::raw::Chain {
        unsafe { self.store.tail().get_unchecked(head.0.get()) }
    }

    pub fn is_empty(&self, head: links::raw::Head<H>) -> bool {
        self.chain(&head).is_empty()
    }

    pub fn push_if_idle(&self, head: links::raw::Head<H>, key: links::raw::Key<'d, P>) {
        let index = key.index();
        let hook = &self.node(key).hook;
        if !hook.is_linked(index) {
            unsafe { hook.push::<false, _>(&self.store, head.0.endpoint(), index) };
        }
    }

    pub fn remove(&self, key: links::raw::Key<'d, P>) {
        let index = key.index();
        let hook = &self.node(key).hook;
        if hook.is_linked(index) {
            unsafe { hook.unlink(&self.store, index) };
        }
    }

    pub fn pop_before(
        &self,
        head: links::raw::Head<H>,
        stop: Option<links::raw::Key<'d, P>>,
    ) -> Option<(links::raw::Key<'d, P>, &T)> {
        let chain = self.chain(&head);
        let index = chain.first()?;
        if stop.map(links::raw::Key::index) == Some(index) {
            return None;
        }
        let key = links::raw::Key(index, PhantomData);
        let node = self.node(key);
        unsafe {
            node.hook
                .unlink_head(&self.store, head.0.endpoint(), chain, index)
        };
        Some((key, &node.value))
    }
}
