/// Equal keys retain equal, stable hashes until removal.
pub trait Hasher<K> {
    fn hash(&self, key: &K) -> u64;
}
