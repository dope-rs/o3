use o3::depot::queue::ring;

pub trait PushBack<T> {
    fn push_back(&mut self, value: T) -> Result<(), T>;
}

impl<T> PushBack<T> for ring::Fifo<T> {
    fn push_back(&mut self, value: T) -> Result<(), T> {
        match self.vacant() {
            Some(vacant) => {
                vacant.push_back(value);
                Ok(())
            }
            None => Err(value),
        }
    }
}
