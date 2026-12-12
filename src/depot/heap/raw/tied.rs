use std::cmp::Ordering;

pub struct Tied<'a, P, T>(pub &'a P, pub T);

impl<P, T: Copy> Clone for Tied<'_, P, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P, T: Copy> Copy for Tied<'_, P, T> {}

impl<P: Ord, T: Ord> PartialEq for Tied<'_, P, T> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 && self.1 == other.1
    }
}

impl<P: Ord, T: Ord> Eq for Tied<'_, P, T> {}

impl<P: Ord, T: Ord> PartialOrd for Tied<'_, P, T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }

    fn lt(&self, other: &Self) -> bool {
        if self.0 == other.0 {
            self.1 < other.1
        } else {
            self.0 < other.0
        }
    }

    fn le(&self, other: &Self) -> bool {
        if self.0 == other.0 {
            self.1 <= other.1
        } else {
            self.0 < other.0
        }
    }
}

impl<P: Ord, T: Ord> Ord for Tied<'_, P, T> {
    fn cmp(&self, other: &Self) -> Ordering {
        match self.0.cmp(other.0) {
            Ordering::Equal => self.1.cmp(&other.1),
            order => order,
        }
    }
}
