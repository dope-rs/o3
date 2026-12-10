pub mod brand;
pub mod local;
pub mod region;

type Pair<'id> = (
    region::Token<region::Identity<'id>>,
    region::Token<region::Identity<'id, 1>>,
);

fn pair<'id>() -> Pair<'id> {
    (region::Token::new(), region::Token::new())
}
