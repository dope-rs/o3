use std::{mem::MaybeUninit, num::NonZero};

type Lane = NonZero<u32>;
type Nodes = [MaybeUninit<Node>];

#[derive(Clone, Copy)]
struct First {
    ticket: u32,
    lane: Lane,
}

impl First {
    fn earlier(self, other: Option<Self>) -> Self {
        match other {
            Some(prior) if prior.ticket < self.ticket => prior,
            _ => self,
        }
    }
}

pub(super) struct Node {
    first: First,
    child: [Option<Lane>; 2],
    parent: Option<Lane>,
    ticket: u32,
    resident: u32,
    entries: u8,
    height: u8,
}

impl Node {
    fn demand(&self) -> [u32; 2] {
        [u32::from(self.entries), self.resident]
    }
}

fn row(nodes: &Nodes, lane: Lane) -> &Node {
    unsafe {
        nodes
            .get_unchecked(lane.get() as usize - 1)
            .assume_init_ref()
    }
}

fn height(nodes: &Nodes, lane: Option<Lane>) -> u8 {
    lane.map_or(0, |at| row(nodes, at).height)
}

#[derive(Default)]
pub(super) struct State([Option<Lane>; 3]);

impl State {
    pub(super) const fn is_empty(&self) -> bool {
        let [zero, one, two] = self.0;
        zero.is_none() && one.is_none() && two.is_none()
    }

    pub(super) unsafe fn demand(nodes: &Nodes, lane: Lane) -> [u32; 2] {
        row(nodes, lane).demand()
    }

    pub(super) unsafe fn oldest(&self, nodes: &Nodes) -> Option<Lane> {
        let mut first = None;
        for root in self.0.into_iter().flatten() {
            first = Some(row(nodes, root).first.earlier(first));
        }
        first.map(|best| best.lane)
    }

    pub(super) unsafe fn eligible(&self, nodes: &Nodes, shared: [u32; 2]) -> Option<Lane> {
        let mut first = None;
        for mut at in self.0.into_iter().take(shared[0].min(2) as usize + 1) {
            while let Some(lane) = at {
                let node = row(nodes, lane);
                let [left, right] = node.child;
                if node.resident > shared[1] {
                    at = left;
                    continue;
                }
                let here = First {
                    ticket: node.ticket,
                    lane,
                };
                first = Some(
                    here.earlier(first)
                        .earlier(left.map(|i| row(nodes, i).first)),
                );
                at = right;
            }
        }
        first.map(|best| best.lane)
    }

    pub(super) unsafe fn insert(
        &mut self,
        nodes: &mut Nodes,
        lane: Lane,
        demand: [u32; 2],
        ticket: u32,
    ) {
        let [entries, resident] = demand;
        let root = unsafe { self.0.get_unchecked_mut(entries as usize) };
        let mut tree = Tree { nodes, root };
        let mut parent = None;
        let mut link = *tree.root;
        let mut right = false;
        while let Some(index) = link {
            let node = row(tree.nodes, index);
            right = (resident, lane) > (node.resident, index);
            parent = Some(index);
            link = node.child[usize::from(right)];
        }
        let vacant = unsafe { tree.nodes.get_unchecked_mut(lane.get() as usize - 1) };
        vacant.write(Node {
            first: First { ticket, lane },
            child: [None; 2],
            parent,
            ticket,
            resident,
            entries: entries as u8,
            height: 1,
        });
        if let Some(index) = parent {
            tree.at(index).child[usize::from(right)] = Some(lane);
            tree.restore(parent);
        } else {
            *tree.root = Some(lane);
        }
    }

    pub(super) unsafe fn remove(&mut self, nodes: &mut Nodes, lane: Lane) {
        let Node {
            entries,
            parent,
            child,
            ..
        } = *row(nodes, lane);
        let root = unsafe { self.0.get_unchecked_mut(usize::from(entries)) };
        let mut tree = Tree { nodes, root };
        let (child, start) = match child {
            [None, child] | [child, None] => (child, parent),
            [Some(left), Some(right)] => {
                let mut heir = right;
                let mut start = right;
                while let Some(next) = row(tree.nodes, heir).child[0] {
                    start = heir;
                    heir = next;
                }
                if heir != right {
                    let tail = row(tree.nodes, heir).child[1];
                    tree.attach(start, false, tail);
                    tree.attach(heir, true, Some(right));
                }
                tree.attach(heir, false, Some(left));
                (Some(heir), Some(start))
            }
        };
        tree.replace(parent, lane, child);
        tree.restore(start);
    }

    pub(super) unsafe fn refresh(&mut self, nodes: &mut Nodes, lane: Lane, demand: [u32; 2]) {
        let node = row(nodes, lane);
        if node.demand() == demand {
            return;
        }
        let ticket = node.ticket;
        unsafe {
            self.remove(nodes, lane);
            self.insert(nodes, lane, demand, ticket);
        }
    }
}

struct Tree<'a> {
    nodes: &'a mut Nodes,
    root: &'a mut Option<Lane>,
}

impl Tree<'_> {
    fn at(&mut self, lane: Lane) -> &mut Node {
        unsafe {
            self.nodes
                .get_unchecked_mut(lane.get() as usize - 1)
                .assume_init_mut()
        }
    }

    fn attach(&mut self, parent: Lane, right: bool, child: Option<Lane>) {
        self.at(parent).child[usize::from(right)] = child;
        if let Some(lane) = child {
            self.at(lane).parent = Some(parent);
        }
    }

    fn replace(&mut self, parent: Option<Lane>, lane: Lane, child: Option<Lane>) {
        if let Some(parent) = parent {
            let right = row(self.nodes, parent).child[1] == Some(lane);
            self.attach(parent, right, child);
        } else {
            *self.root = child;
            if let Some(child) = child {
                self.at(child).parent = None;
            }
        }
    }

    fn rotate(&mut self, lane: Lane, pivot: Lane, right: bool) {
        let between = row(self.nodes, pivot).child[usize::from(!right)];
        self.attach(lane, right, between);
        self.attach(pivot, !right, Some(lane));
        self.update::<false>(lane);
    }

    fn update<const BALANCE: bool>(&mut self, lane: Lane) -> Lane {
        let node = row(self.nodes, lane);
        let mut first = First {
            ticket: node.ticket,
            lane,
        };
        let [left, right] = node.child.map(|child| {
            let Some(at) = child else { return 0 };
            let next = row(self.nodes, at);
            first = first.earlier(Some(next.first));
            next.height
        });
        if BALANCE && left.abs_diff(right) > 1 {
            let side = right > left;
            let Some(mut pivot) = node.child[usize::from(side)] else {
                unreachable!("height");
            };
            let child = row(self.nodes, pivot).child;
            if let Some(inner) = child[usize::from(!side)]
                && row(self.nodes, inner).height > height(self.nodes, child[usize::from(side)])
            {
                self.rotate(pivot, inner, !side);
                self.attach(lane, side, Some(inner));
                pivot = inner;
            }
            self.rotate(lane, pivot, side);
            return self.update::<false>(pivot);
        }
        let node = self.at(lane);
        node.first = first;
        node.height = left.max(right) + 1;
        lane
    }

    fn restore(&mut self, mut at: Option<Lane>) {
        while let Some(lane) = at {
            let parent = row(self.nodes, lane).parent;
            let root = self.update::<true>(lane);
            if root != lane {
                self.replace(parent, lane, Some(root));
            }
            at = parent;
        }
    }
}

const _: () = {
    assert!(size_of::<Node>() == 32);
    assert!(size_of::<State>() == 12);
};
