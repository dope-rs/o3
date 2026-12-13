pub mod brand;
pub mod raw;
pub mod region;
pub mod turn;

type Pair<'id> = (
    region::Token<region::Identity<'id>>,
    region::Token<region::Identity<'id, 1>>,
);
