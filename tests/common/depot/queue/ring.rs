use o3::depot::queue::ring;

pub trait Fill<T> {
    fn fill(&mut self, items: impl IntoIterator<Item = T>);
}

impl<T> Fill<T> for ring::Fifo<T> {
    fn fill(&mut self, items: impl IntoIterator<Item = T>) {
        for value in items {
            assert!(self.vacant().map(|slot| slot.push_back(value)).is_some());
        }
    }
}
