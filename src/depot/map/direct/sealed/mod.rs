use std::ops::ControlFlow;

use crate::depot::{index::Initialized, map::direct, queue::links};

pub(super) mod occupied;
pub(super) mod table;

type Live<S, P> = crate::depot::raw::Proof<(S, links::Index), Initialized<P>>;
type Selection<K, O, V = O> = Result<ControlFlow<O, V>, direct::Error<K>>;
