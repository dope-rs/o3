pub mod brand;
pub mod region;

type Pair<'id> = (
    region::Token<region::Identity<'id>>,
    region::Token<region::Identity<'id, 1>>,
);

const fn pair<'id>() -> Pair<'id> {
    (region::Token::new(), region::Token::new())
}
