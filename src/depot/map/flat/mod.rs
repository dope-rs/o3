use crate::depot;

pub mod errors;

/// The retained table and admission context own one unused logical entry.
/// Its nonempty directory has spare capacity through the consuming query.
pub struct Available;

impl depot::raw::Sealed for Available {}

/// This exact table retains an initialized entry with the retained hash, satisfying
/// every invocation of the retained matcher throughout the query. Its context
/// preserves membership until the occupied entry and original context are returned.
pub struct Member;

impl depot::raw::Sealed for Member {}
