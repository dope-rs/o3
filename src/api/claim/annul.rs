pub trait Annul<T>: Sized {
    fn annul(self, live: T);
}
